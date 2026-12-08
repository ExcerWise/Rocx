//! Read/write path confinement sandbox for automated command and control execution (R7).

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write as _};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_contracts::EngineError;
use rocx_io::IoError;

use crate::error::CommandError;

static TEMP_WRITE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Path confinement policy controlling filesystem reads and writes in [`crate::EditorSession`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PathSandbox {
    read_roots: Vec<PathBuf>,
    write_roots: Vec<PathBuf>,
    confined: bool,
}

impl PathSandbox {
    /// Creates an unrestricted sandbox for interactive desktop file dialogs.
    ///
    /// Still rejects empty paths, NUL bytes, and remote UNC or device paths.
    #[must_use]
    pub fn unrestricted() -> Self {
        Self {
            read_roots: Vec::new(),
            write_roots: Vec::new(),
            confined: false,
        }
    }

    /// Creates a confined sandbox restricting reads to `read_roots` and writes to `write_roots`.
    ///
    /// Existing directory roots are canonicalized at construction; any non-existent,
    /// non-directory, traversal, or UNC root is discarded so containment fails closed.
    #[must_use]
    pub fn confined(read_roots: Vec<PathBuf>, write_roots: Vec<PathBuf>) -> Self {
        Self {
            read_roots: canonicalize_roots(read_roots),
            write_roots: canonicalize_roots(write_roots),
            confined: true,
        }
    }

    /// Returns `true` when path confinement is active.
    #[must_use]
    pub const fn is_confined(&self) -> bool {
        self.confined
    }

    /// Returns canonicalized read roots configured on this sandbox.
    #[must_use]
    pub fn read_roots(&self) -> &[PathBuf] {
        &self.read_roots
    }

    /// Returns canonicalized write roots configured on this sandbox.
    #[must_use]
    pub fn write_roots(&self) -> &[PathBuf] {
        &self.write_roots
    }

    /// Validates and resolves `raw` for reading a file.
    pub fn resolve_read_path(&self, raw: &Path) -> Result<PathBuf, CommandError> {
        validate_basic_path(raw, self.confined)?;
        if !self.confined {
            return Ok(raw.to_path_buf());
        }
        resolve_confined_read_file(&self.read_roots, raw)
    }

    /// Validates and resolves `raw` for reading a directory (such as `templatesDir`).
    pub fn resolve_read_dir(&self, raw: &Path) -> Result<PathBuf, CommandError> {
        validate_basic_path(raw, self.confined)?;
        if !self.confined {
            return Ok(raw.to_path_buf());
        }
        resolve_confined_read_dir(&self.read_roots, raw)
    }

    /// Validates and resolves `raw` for writing a file (existing or non-existent target).
    pub fn resolve_write_path(&self, raw: &Path) -> Result<PathBuf, CommandError> {
        validate_basic_path(raw, self.confined)?;
        if !self.confined {
            return Ok(raw.to_path_buf());
        }
        resolve_confined_write_file(&self.write_roots, raw)
    }
}

fn canonicalize_roots(roots: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out = Vec::with_capacity(roots.len());
    for root in roots {
        if validate_basic_path(&root, true).is_err() {
            continue;
        }
        let Ok(canon) = std::fs::canonicalize(&root) else {
            continue;
        };
        if !std::fs::metadata(&canon).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        if !out.contains(&canon) {
            out.push(canon);
        }
    }
    out
}

fn validate_basic_path(raw: &Path, confined: bool) -> Result<(), CommandError> {
    let bytes = raw.as_os_str().as_encoded_bytes();
    if bytes.is_empty() || bytes.contains(&0) {
        return Err(if confined {
            CommandError::SandboxViolation("empty or NUL-byte path rejected by sandbox".to_owned())
        } else {
            CommandError::BadRequest("invalid file path".to_owned())
        });
    }

    if is_unc_or_device_prefix(raw, bytes) {
        return Err(CommandError::SandboxViolation(format!(
            "remote UNC or device path blocked: `{}`",
            raw.display()
        )));
    }

    if raw
        .components()
        .any(|c| matches!(c, Component::Normal(seg) if is_reserved_dos_device_component(seg)))
    {
        return Err(CommandError::SandboxViolation(format!(
            "reserved DOS device path blocked: `{}`",
            raw.display()
        )));
    }

    if confined {
        if !raw.is_absolute() {
            return Err(CommandError::SandboxViolation(format!(
                "confined path must be absolute: `{}`",
                raw.display()
            )));
        }
        for component in raw.components() {
            match component {
                Component::ParentDir => {
                    return Err(CommandError::SandboxViolation(format!(
                        "path traversal `..` blocked by sandbox: `{}`",
                        raw.display()
                    )));
                }
                Component::CurDir => {
                    return Err(CommandError::SandboxViolation(format!(
                        "non-canonical `.` segment blocked by sandbox: `{}`",
                        raw.display()
                    )));
                }
                Component::Prefix(prefix) if !is_allowed_disk_prefix(prefix.kind()) => {
                    return Err(CommandError::SandboxViolation(format!(
                        "disallowed path prefix blocked by sandbox: `{}`",
                        raw.display()
                    )));
                }
                Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {}
            }
        }
    }

    Ok(())
}

fn is_reserved_dos_device_component(component: &OsStr) -> bool {
    let Some(s) = component.to_str() else {
        return false;
    };
    let stem = s
        .trim_end_matches([' ', '.'])
        .split('.')
        .next()
        .unwrap_or("");
    matches_dos_device_stem(stem)
}

fn matches_dos_device_stem(stem: &str) -> bool {
    if stem.eq_ignore_ascii_case("CON")
        || stem.eq_ignore_ascii_case("PRN")
        || stem.eq_ignore_ascii_case("AUX")
        || stem.eq_ignore_ascii_case("NUL")
    {
        return true;
    }
    let bytes = stem.as_bytes();
    if bytes.len() == 4 && matches!(bytes[3], b'1'..=b'9') {
        let prefix = &stem[..3];
        return prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT");
    }
    false
}

fn is_allowed_disk_prefix(kind: Prefix<'_>) -> bool {
    matches!(kind, Prefix::Disk(_) | Prefix::VerbatimDisk(_))
}

fn is_unc_or_device_prefix(raw: &Path, bytes: &[u8]) -> bool {
    if bytes.starts_with(b"//") || bytes.starts_with(b"/\\") || bytes.starts_with(b"\\/") {
        return true;
    }

    if let Some(Component::Prefix(prefix)) = raw.components().next() {
        return !is_allowed_disk_prefix(prefix.kind());
    }

    bytes.starts_with(b"\\\\")
}

fn resolve_confined_read_file(roots: &[PathBuf], raw: &Path) -> Result<PathBuf, CommandError> {
    if roots.is_empty() {
        return Err(CommandError::SandboxViolation(
            "no confined read roots are configured".to_owned(),
        ));
    }

    match std::fs::symlink_metadata(raw) {
        Ok(_meta) => {
            let canon = std::fs::canonicalize(raw).map_err(|_| {
                CommandError::SandboxViolation(format!(
                    "read path `{}` failed canonicalization",
                    raw.display()
                ))
            })?;
            if !roots.iter().any(|r| canon.starts_with(r) && canon != *r) {
                return Err(CommandError::SandboxViolation(format!(
                    "read path `{}` resolves outside confined read roots",
                    raw.display()
                )));
            }
            Ok(canon)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            // Inspect nearest existing ancestor so missing paths outside read_roots never act as
            // an existence oracle and dangling symlinks still fail as SandboxViolation.
            ensure_existing_ancestor_inside_roots(roots, raw, "read")?;
            Err(CommandError::Io(IoError::InvalidInput(format!(
                "unable to open `{}`: {err}",
                raw.display()
            ))))
        }
        Err(_) => Err(CommandError::SandboxViolation(format!(
            "read path `{}` is outside or inaccessible in sandbox",
            raw.display()
        ))),
    }
}

fn resolve_confined_read_dir(roots: &[PathBuf], raw: &Path) -> Result<PathBuf, CommandError> {
    if roots.is_empty() {
        return Err(CommandError::SandboxViolation(
            "no confined read roots are configured".to_owned(),
        ));
    }
    let canon = std::fs::canonicalize(raw).map_err(|_| {
        CommandError::SandboxViolation(format!(
            "read directory `{}` does not exist or failed canonicalization",
            raw.display()
        ))
    })?;
    if !roots.iter().any(|r| canon.starts_with(r)) {
        return Err(CommandError::SandboxViolation(format!(
            "read directory `{}` resolves outside confined read roots",
            raw.display()
        )));
    }
    if !std::fs::metadata(&canon).is_ok_and(|m| m.is_dir()) {
        return Err(CommandError::SandboxViolation(format!(
            "read directory `{}` is not a directory",
            raw.display()
        )));
    }
    Ok(canon)
}

fn resolve_confined_write_file(roots: &[PathBuf], raw: &Path) -> Result<PathBuf, CommandError> {
    if roots.is_empty() {
        return Err(CommandError::SandboxViolation(
            "no confined write roots are configured".to_owned(),
        ));
    }

    match std::fs::symlink_metadata(raw) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(CommandError::SandboxViolation(format!(
                    "write target `{}` cannot be a symlink",
                    raw.display()
                )));
            }
            let canon = std::fs::canonicalize(raw).map_err(|_| {
                CommandError::SandboxViolation(format!(
                    "write target `{}` failed canonicalization",
                    raw.display()
                ))
            })?;
            if !roots.iter().any(|r| canon.starts_with(r) && canon != *r) {
                return Err(CommandError::SandboxViolation(format!(
                    "write target `{}` resolves outside confined write roots",
                    raw.display()
                )));
            }
            if meta.is_dir() || std::fs::metadata(&canon).is_ok_and(|m| m.is_dir()) {
                return Err(CommandError::SandboxViolation(format!(
                    "write target `{}` cannot overwrite a directory",
                    raw.display()
                )));
            }
            Ok(canon)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            let (canon_ancestor, tail) =
                ensure_existing_ancestor_inside_roots(roots, raw, "write")?;
            let mut resolved = canon_ancestor;
            for seg in tail.into_iter().rev() {
                resolved.push(seg);
            }
            Ok(resolved)
        }
        Err(err) => Err(CommandError::SandboxViolation(format!(
            "write target `{}` blocked by filesystem metadata check: {err}",
            raw.display()
        ))),
    }
}

fn ensure_existing_ancestor_inside_roots(
    roots: &[PathBuf],
    raw: &Path,
    kind_label: &str,
) -> Result<(PathBuf, Vec<OsString>), CommandError> {
    let mut cur = raw.to_path_buf();
    let mut tail = Vec::new();

    loop {
        match std::fs::symlink_metadata(&cur) {
            Ok(_) => {
                let canon_ancestor = std::fs::canonicalize(&cur).map_err(|_| {
                    CommandError::SandboxViolation(format!(
                        "{kind_label} ancestor `{}` failed canonicalization",
                        cur.display()
                    ))
                })?;
                if !roots.iter().any(|r| canon_ancestor.starts_with(r)) {
                    return Err(CommandError::SandboxViolation(format!(
                        "{kind_label} path `{}` resolves outside confined roots",
                        raw.display()
                    )));
                }
                if !std::fs::metadata(&canon_ancestor).is_ok_and(|m| m.is_dir()) {
                    return Err(CommandError::SandboxViolation(format!(
                        "{kind_label} ancestor `{}` is not a directory",
                        cur.display()
                    )));
                }
                return Ok((canon_ancestor, tail));
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                let Some(Component::Normal(seg)) = cur.components().next_back() else {
                    return Err(CommandError::SandboxViolation(format!(
                        "{kind_label} path `{}` has no valid ancestor",
                        raw.display()
                    )));
                };
                tail.push(seg.to_os_string());
                if !cur.pop() {
                    return Err(CommandError::SandboxViolation(format!(
                        "{kind_label} path `{}` has no existing ancestor",
                        raw.display()
                    )));
                }
            }
            Err(err) => {
                return Err(CommandError::SandboxViolation(format!(
                    "{kind_label} path `{}` blocked by metadata error: {err}",
                    raw.display()
                )));
            }
        }
    }
}

/// Rejects symlinks and non-regular files at `raw_path` via `symlink_metadata`.
///
/// Callers resolving paths through [`PathSandbox::resolve_read_path`] should pass the caller's
/// original leaf path here as well, because canonicalization dereferences in-sandbox symlinks.
pub fn ensure_safe_read_leaf(raw_path: &Path) -> Result<(), CommandError> {
    let meta = std::fs::symlink_metadata(raw_path).map_err(|err| {
        CommandError::Io(IoError::InvalidInput(format!(
            "unable to stat `{}`: {err}",
            raw_path.display()
        )))
    })?;
    if meta.file_type().is_symlink() {
        return Err(CommandError::SandboxViolation(format!(
            "read path `{}` cannot be a symlink",
            raw_path.display()
        )));
    }
    if !meta.file_type().is_file() {
        return Err(CommandError::Io(IoError::InvalidInput(format!(
            "`{}` is not a regular file",
            raw_path.display()
        ))));
    }
    Ok(())
}

/// Opens `path`, verifies it is a non-symlink regular file, and reads up to `max_bytes`.
///
/// Pre-checks both `symlink_metadata` and opened file descriptor metadata and bounds `Read::take`
/// before allocating the full buffer, failing with [`EngineError::ResourceLimitExceeded`] if the
/// file exceeds `max_bytes`.
pub fn read_bounded_regular_file(path: &Path, max_bytes: usize) -> Result<Vec<u8>, CommandError> {
    ensure_safe_read_leaf(path)?;
    let file = File::open(path).map_err(|err| {
        CommandError::Io(IoError::InvalidInput(format!(
            "unable to open `{}`: {err}",
            path.display()
        )))
    })?;
    let meta = file.metadata().map_err(|err| {
        CommandError::Io(IoError::InvalidInput(format!(
            "unable to stat `{}`: {err}",
            path.display()
        )))
    })?;
    if !meta.is_file() {
        return Err(CommandError::Io(IoError::InvalidInput(format!(
            "`{}` is not a regular file",
            path.display()
        ))));
    }
    if u64::try_from(max_bytes).is_ok_and(|cap| meta.len() > cap) {
        return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
            format!("file `{}` exceeds {max_bytes} byte limit", path.display()),
        )));
    }
    let cap = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let initial = usize::try_from(meta.len()).unwrap_or(0).min(max_bytes);
    let mut bytes = Vec::with_capacity(initial);
    file.take(cap).read_to_end(&mut bytes).map_err(|err| {
        CommandError::Io(IoError::InvalidInput(format!(
            "unable to read `{}`: {err}",
            path.display()
        )))
    })?;
    if bytes.len() > max_bytes {
        return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
            format!("file `{}` exceeds {max_bytes} byte limit", path.display()),
        )));
    }
    Ok(bytes)
}

/// Resolves `raw_path` through `sandbox`, rejects leaf symlinks and non-regular files, and reads
/// up to `max_bytes` bytes.
pub fn read_sandboxed_regular_file(
    sandbox: &PathSandbox,
    raw_path: &Path,
    max_bytes: usize,
) -> Result<(PathBuf, Vec<u8>), CommandError> {
    let resolved = sandbox.resolve_read_path(raw_path)?;
    ensure_safe_read_leaf(raw_path)?;
    let bytes = read_bounded_regular_file(&resolved, max_bytes)?;
    Ok((resolved, bytes))
}

/// Rejects symlinks and directories at an existing write `target` path via `symlink_metadata`.
pub fn ensure_safe_write_leaf(sandbox: &PathSandbox, target: &Path) -> Result<(), CommandError> {
    match std::fs::symlink_metadata(target) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(CommandError::SandboxViolation(format!(
                    "write target `{}` cannot be a symlink",
                    target.display()
                )));
            }
            if meta.is_dir() {
                let msg = format!(
                    "write target `{}` cannot overwrite a directory",
                    target.display()
                );
                return Err(if sandbox.is_confined() {
                    CommandError::SandboxViolation(msg)
                } else {
                    CommandError::Io(IoError::InvalidInput(msg))
                });
            }
            Ok(())
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(CommandError::Io(IoError::InvalidInput(format!(
            "unable to inspect `{}`: {err}",
            target.display()
        )))),
    }
}

/// Validates `raw_path` against `sandbox`, creates missing parent directories within confined
/// roots, and atomically writes `bytes` via a unique sibling temporary file and rename.
pub fn write_atomic_bytes(
    sandbox: &PathSandbox,
    raw_path: &Path,
    bytes: &[u8],
) -> Result<PathBuf, CommandError> {
    let pre_verified = sandbox.resolve_write_path(raw_path)?;
    if let Some(parent) = pre_verified.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|err| {
            CommandError::Io(IoError::InvalidInput(format!(
                "unable to create directory `{}`: {err}",
                parent.display()
            )))
        })?;
    }

    let final_target = sandbox.resolve_write_path(raw_path)?;
    let canon_parent = verify_canonical_write_parent(sandbox, &final_target)?;
    ensure_safe_write_leaf(sandbox, &final_target)?;
    write_atomic_via_sibling_temp(&canon_parent, &final_target, bytes)?;
    Ok(final_target)
}

struct TempFileGuard {
    path: Option<PathBuf>,
}

impl TempFileGuard {
    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn verify_canonical_write_parent(
    sandbox: &PathSandbox,
    target: &Path,
) -> Result<PathBuf, CommandError> {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let canon_parent = std::fs::canonicalize(parent).map_err(|err| {
        if sandbox.is_confined() {
            CommandError::SandboxViolation(format!(
                "write parent `{}` failed canonicalization: {err}",
                parent.display()
            ))
        } else {
            CommandError::Io(IoError::InvalidInput(format!(
                "unable to canonicalize directory `{}`: {err}",
                parent.display()
            )))
        }
    })?;
    if sandbox.is_confined()
        && !sandbox
            .write_roots()
            .iter()
            .any(|root| canon_parent.starts_with(root))
    {
        return Err(CommandError::SandboxViolation(format!(
            "write parent `{}` resolves outside confined write roots",
            parent.display()
        )));
    }
    if !std::fs::metadata(&canon_parent).is_ok_and(|m| m.is_dir()) {
        return Err(CommandError::SandboxViolation(format!(
            "write parent `{}` is not a directory",
            canon_parent.display()
        )));
    }
    Ok(canon_parent)
}

fn write_atomic_via_sibling_temp(
    canon_parent: &Path,
    final_target: &Path,
    bytes: &[u8],
) -> Result<(), CommandError> {
    for _ in 0..16 {
        let seq = TEMP_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path =
            canon_parent.join(format!(".rust_docx_tmp_{}_{}.tmp", std::process::id(), seq));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
        {
            Ok(file) => return write_temp_and_rename(file, &tmp_path, final_target, bytes),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => {
                return Err(CommandError::Io(IoError::InvalidInput(format!(
                    "unable to create temporary file in `{}`: {err}",
                    canon_parent.display()
                ))));
            }
        }
    }
    Err(CommandError::Io(IoError::InvalidInput(format!(
        "exhausted temporary filename attempts in `{}`",
        canon_parent.display()
    ))))
}

fn write_temp_and_rename(
    mut file: File,
    tmp_path: &Path,
    final_target: &Path,
    bytes: &[u8],
) -> Result<(), CommandError> {
    let mut guard = TempFileGuard {
        path: Some(tmp_path.to_path_buf()),
    };
    file.write_all(bytes)
        .and_then(|()| file.flush())
        .and_then(|()| file.sync_all())
        .map_err(|err| {
            CommandError::Io(IoError::InvalidInput(format!(
                "unable to write `{}`: {err}",
                tmp_path.display()
            )))
        })?;
    drop(file);
    std::fs::rename(tmp_path, final_target).map_err(|err| {
        CommandError::Io(IoError::InvalidInput(format!(
            "unable to replace `{}`: {err}",
            final_target.display()
        )))
    })?;
    guard.disarm();
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_contracts::ControlErrorCode;
    use rocx_store::{
        OoxmlPackage, StyleDefinition, StyleKind, StyleOp, embedded_default_normal_dotx,
    };
    use serde_json::json;

    use crate::commands::CommandRequest;
    use crate::error::CommandError;
    use crate::session::{EditorSession, SessionConfig};

    use super::PathSandbox;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rust_docx_sandbox_{prefix}_{}_{}",
                std::process::id(),
                seq
            ));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(windows)]
    fn create_dir_link(target_dir: &Path, link_dir: &Path) {
        let output = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link_dir.to_string_lossy(),
                &target_dir.to_string_lossy(),
            ])
            .output()
            .expect("invoke mklink /J");
        assert!(
            output.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(unix)]
    fn create_dir_link(target_dir: &Path, link_dir: &Path) {
        std::os::unix::fs::symlink(target_dir, link_dir).expect("create symlink");
    }

    #[cfg(unix)]
    fn create_file_symlink_if_supported(target_file: &Path, link_file: &Path) -> bool {
        std::os::unix::fs::symlink(target_file, link_file).is_ok()
    }

    #[cfg(windows)]
    fn create_file_symlink_if_supported(target_file: &Path, link_file: &Path) -> bool {
        std::os::windows::fs::symlink_file(target_file, link_file).is_ok()
    }

    fn assert_reads_blocked(sandbox: &PathSandbox, paths: &[PathBuf]) {
        for path in paths {
            let err = sandbox
                .resolve_read_path(path)
                .expect_err("must reject read escape");
            assert!(
                matches!(err, CommandError::SandboxViolation(_)),
                "expected SandboxViolation for read `{}` got {err:?}",
                path.display()
            );
        }
    }

    fn assert_writes_blocked(sandbox: &PathSandbox, paths: &[PathBuf]) {
        for path in paths {
            let err = sandbox
                .resolve_write_path(path)
                .expect_err("must reject write escape");
            assert!(
                matches!(err, CommandError::SandboxViolation(_)),
                "expected SandboxViolation for write `{}` got {err:?}",
                path.display()
            );
        }
    }

    fn assert_missing_roots_and_unrestricted_defaults(
        missing_dir: PathBuf,
        readable: &Path,
        valid_new_write: &Path,
    ) {
        let empty_sandbox = PathSandbox::confined(vec![missing_dir.clone()], vec![missing_dir]);
        assert!(empty_sandbox.read_roots().is_empty());
        assert!(empty_sandbox.write_roots().is_empty());
        assert!(matches!(
            empty_sandbox.resolve_read_path(readable),
            Err(CommandError::SandboxViolation(_))
        ));
        assert!(matches!(
            empty_sandbox.resolve_write_path(valid_new_write),
            Err(CommandError::SandboxViolation(_))
        ));

        let unrestricted = PathSandbox::unrestricted();
        assert!(unrestricted.resolve_read_path(Path::new("")).is_err());
        assert!(
            unrestricted
                .resolve_read_path(Path::new("a\0b.docx"))
                .is_err()
        );
        assert!(matches!(
            unrestricted.resolve_read_path(Path::new(r"\\evil-smb\share\x.docx")),
            Err(CommandError::SandboxViolation(_))
        ));
        assert!(matches!(
            unrestricted.resolve_write_path(Path::new("//evil-smb/share/x.docx")),
            Err(CommandError::SandboxViolation(_))
        ));
    }

    #[test]
    fn sandbox_blocks_traversal_unc_nul_and_symlink_escapes() {
        let root = TempDirGuard::new("main");
        let read_dir = root.path().join("read");
        let write_dir = root.path().join("write");
        let outside_dir = root.path().join("outside");
        let missing_dir = root.path().join("does_not_exist");
        std::fs::create_dir_all(&read_dir).unwrap();
        std::fs::create_dir_all(&write_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let readable = read_dir.join("input.docx");
        std::fs::write(&readable, b"doc").unwrap();
        let existing_writable = write_dir.join("existing.docx");
        std::fs::write(&existing_writable, b"doc").unwrap();
        let outside_file = outside_dir.join("secret.docx");
        std::fs::write(&outside_file, b"secret").unwrap();

        let read_link = read_dir.join("escape_read");
        create_dir_link(&outside_dir, &read_link);
        let write_link = write_dir.join("escape_write");
        create_dir_link(&outside_dir, &write_link);
        let dangling_dir = write_dir.join("dangling_dir");
        create_dir_link(&missing_dir, &dangling_dir);

        let sandbox = PathSandbox::confined(vec![read_dir.clone()], vec![write_dir.clone()]);

        let canon_read = sandbox.resolve_read_path(&readable).unwrap();
        assert!(sandbox.resolve_read_path(&canon_read).is_ok());
        assert!(sandbox.resolve_read_dir(&read_dir).is_ok());
        assert!(sandbox.resolve_write_path(&existing_writable).is_ok());
        let valid_new_write = write_dir.join("nested/output.docx");
        assert!(sandbox.resolve_write_path(&valid_new_write).is_ok());

        let mut bad_read_paths = vec![
            PathBuf::from(""),
            PathBuf::from("."),
            PathBuf::from("./relative.docx"),
            PathBuf::from("relative.docx"),
            PathBuf::from("bad\0name.docx"),
            PathBuf::from(r"\\evil-smb\share\x.docx"),
            PathBuf::from("//evil-smb/share/x.docx"),
            PathBuf::from(r"/\evil-smb\share\x.docx"),
            read_dir.join("../outside/secret.docx"),
            read_link.join("secret.docx"),
            dangling_dir.join("ghost.docx"),
            outside_file,
            outside_dir.join("missing_outside.docx"),
            write_dir.join("existing.docx"),
            read_dir.join("NUL"),
            read_dir.join("NUL.docx"),
            read_dir.join("missing/nul.dotx"),
            read_dir.clone(),
        ];
        let dangling_read_leaf = read_dir.join("dangling_leaf.docx");
        if create_file_symlink_if_supported(
            &outside_dir.join("missing_secret.docx"),
            &dangling_read_leaf,
        ) {
            bad_read_paths.push(dangling_read_leaf);
        }
        #[cfg(windows)]
        {
            bad_read_paths.push(PathBuf::from("C:relative.docx"));
            bad_read_paths.push(PathBuf::from(r"\root_relative.docx"));
            bad_read_paths.push(PathBuf::from(r"\\?\UNC\evil-smb\share\x.docx"));
            bad_read_paths.push(PathBuf::from(r"\\.\PhysicalDrive0"));
        }
        assert_reads_blocked(&sandbox, &bad_read_paths);

        let mut bad_write_paths = vec![
            PathBuf::from(""),
            PathBuf::from("."),
            PathBuf::from("./relative_out.docx"),
            PathBuf::from("relative_out.docx"),
            PathBuf::from("bad\0out.docx"),
            PathBuf::from(r"\\evil-smb\share\out.docx"),
            PathBuf::from("//evil-smb/share/out.docx"),
            write_dir.join("../outside/pwned.docx"),
            write_link.join("new_dir/pwned.docx"),
            dangling_dir.join("pwned.docx"),
            outside_dir.join("brand_new_subdir/pwned.docx"),
            existing_writable.join("child.docx"),
            write_dir.clone(),
            write_dir.join("NUL"),
            write_dir.join("NUL.docx"),
            write_dir.join("missing/COM1.docx"),
            read_dir.join("should_not_write.docx"),
        ];
        let dangling_write_leaf = write_dir.join("dangling_leaf.docx");
        if create_file_symlink_if_supported(
            &outside_dir.join("missing_pwned.docx"),
            &dangling_write_leaf,
        ) {
            bad_write_paths.push(dangling_write_leaf);
        }
        let inside_write_leaf_link = write_dir.join("alias_inside.docx");
        if create_file_symlink_if_supported(&existing_writable, &inside_write_leaf_link) {
            bad_write_paths.push(inside_write_leaf_link);
        }
        #[cfg(windows)]
        {
            bad_write_paths.push(PathBuf::from("C:relative_out.docx"));
            bad_write_paths.push(PathBuf::from(r"\\?\UNC\evil-smb\share\out.docx"));
        }
        assert_writes_blocked(&sandbox, &bad_write_paths);

        assert_missing_roots_and_unrestricted_defaults(missing_dir, &readable, &valid_new_write);
    }

    #[test]
    fn unrestricted_sandbox_blocks_dos_devices_without_false_positives() {
        let root = TempDirGuard::new("unrestricted_dos");
        let dir = root.path();
        let unrestricted = PathSandbox::unrestricted();

        for blocked in [dir.join("NUL"), dir.join("NUL.docx")] {
            assert!(
                matches!(
                    unrestricted.resolve_read_path(&blocked),
                    Err(CommandError::SandboxViolation(_))
                ),
                "unrestricted read should block `{}`",
                blocked.display()
            );
            assert!(
                matches!(
                    unrestricted.resolve_write_path(&blocked),
                    Err(CommandError::SandboxViolation(_))
                ),
                "unrestricted write should block `{}`",
                blocked.display()
            );
        }

        for allowed in [dir.join("nullifier.docx"), dir.join("concord.docx")] {
            assert_eq!(
                unrestricted.resolve_read_path(&allowed).unwrap(),
                allowed,
                "unrestricted read should allow `{}`",
                allowed.display()
            );
            assert_eq!(
                unrestricted.resolve_write_path(&allowed).unwrap(),
                allowed,
                "unrestricted write should allow `{}`",
                allowed.display()
            );
        }
    }

    #[test]
    fn session_sandbox_gates_all_command_file_reads_and_writes() {
        let root = TempDirGuard::new("session_gate");
        let read_dir = root.path().join("read");
        let write_dir = root.path().join("write");
        let outside_dir = root.path().join("outside");
        std::fs::create_dir_all(&read_dir).unwrap();
        std::fs::create_dir_all(&write_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let doc_bytes = OoxmlPackage::new_blank().to_bytes().unwrap();
        let read_doc = read_dir.join("doc.docx");
        let outside_doc = outside_dir.join("outside.docx");
        std::fs::write(&read_doc, &doc_bytes).unwrap();
        std::fs::write(&outside_doc, &doc_bytes).unwrap();

        let mut tpl_store = rocx_store::TreePackageStore::new(embedded_default_normal_dotx());
        tpl_store
            .apply_style_op(StyleOp::CreateStyle(StyleDefinition::new(
                StyleKind::Paragraph,
                "SandboxStyle",
                "Sandbox Style",
            )))
            .unwrap();
        let tpl_bytes = tpl_store.package().to_bytes().unwrap();
        let read_tpl = read_dir.join("tpl.dotx");
        let outside_tpl = outside_dir.join("outside.dotx");
        std::fs::write(&read_tpl, &tpl_bytes).unwrap();
        std::fs::write(&outside_tpl, &tpl_bytes).unwrap();

        let png_bytes = base64_decode_1x1_png();
        let read_png = read_dir.join("img.png");
        let outside_png = outside_dir.join("img.png");
        std::fs::write(&read_png, &png_bytes).unwrap();
        std::fs::write(&outside_png, &png_bytes).unwrap();

        let sandbox = PathSandbox::confined(vec![read_dir.clone()], vec![write_dir.clone()]);
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session.set_sandbox(sandbox.clone());

        // Preserved across failed/panicking protected mutations.
        let _ = session.execute_command(CommandRequest::new(
            rocx_contracts::CommandId::new("file.open").unwrap(),
            json!({ "path": outside_doc.to_string_lossy() }),
        ));
        assert_eq!(session.sandbox(), &sandbox);

        // Escapes blocked with SandboxViolation across file.*, style.*, and image.insert.
        for (cmd_id, params) in [
            (
                "file.open",
                json!({ "path": outside_doc.to_string_lossy() }),
            ),
            (
                "file.open",
                json!({ "path": read_doc.to_string_lossy(), "templatesDir": outside_dir.to_string_lossy() }),
            ),
            (
                "file.newFromTemplate",
                json!({ "path": outside_tpl.to_string_lossy() }),
            ),
            (
                "file.newFromTemplate",
                json!({ "templatesDir": outside_dir.to_string_lossy() }),
            ),
            (
                "file.saveAs",
                json!({ "path": outside_dir.join("out.docx").to_string_lossy() }),
            ),
            (
                "file.export",
                json!({ "path": outside_dir.join("out.md").to_string_lossy(), "format": "md" }),
            ),
            (
                "style.importFromTemplate",
                json!({ "path": outside_tpl.to_string_lossy() }),
            ),
            (
                "image.insert",
                json!({ "path": outside_png.to_string_lossy() }),
            ),
        ] {
            let err = session
                .execute_command(CommandRequest::new(
                    rocx_contracts::CommandId::new(cmd_id).unwrap(),
                    params,
                ))
                .expect_err("confined command must reject outside path");
            assert!(
                matches!(err, CommandError::SandboxViolation(_)),
                "expected SandboxViolation for {cmd_id}, got {err:?}"
            );
            assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
        }

        // Allowed read works, but saving back to read_dir (not in write_roots) fails!
        session
            .execute_command(CommandRequest::new(
                rocx_contracts::CommandId::new("file.open").unwrap(),
                json!({ "path": read_doc.to_string_lossy() }),
            ))
            .unwrap();
        let save_err = session
            .execute_command(CommandRequest::new(
                rocx_contracts::CommandId::new("file.save").unwrap(),
                json!({}),
            ))
            .expect_err("file.save onto read-only root must be rejected");
        assert!(matches!(save_err, CommandError::SandboxViolation(_)));

        // Allowed template style import, image insert, saveAs, save, and export inside confined roots.
        session
            .execute_command(CommandRequest::new(
                rocx_contracts::CommandId::new("style.importFromTemplate").unwrap(),
                json!({ "path": read_tpl.to_string_lossy() }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                rocx_contracts::CommandId::new("image.insert").unwrap(),
                json!({ "path": read_png.to_string_lossy() }),
            ))
            .unwrap();
        let save_target = write_dir.join("sub/saved.docx");
        session
            .execute_command(CommandRequest::new(
                rocx_contracts::CommandId::new("file.saveAs").unwrap(),
                json!({ "path": save_target.to_string_lossy() }),
            ))
            .unwrap();
        assert!(save_target.exists());
        session
            .execute_command(CommandRequest::new(
                rocx_contracts::CommandId::new("file.save").unwrap(),
                json!({}),
            ))
            .unwrap();
        let export_md = write_dir.join("sub/out.md");
        session
            .execute_command(CommandRequest::new(
                rocx_contracts::CommandId::new("file.export").unwrap(),
                json!({ "path": export_md.to_string_lossy(), "format": "md" }),
            ))
            .unwrap();
        assert!(export_md.exists());

        // file.updateAttachedTemplate gates both templatesDir and confirm=true target template.
        let mut attached_pkg = rocx_io::FormatRegistry::with_builtin_codecs()
            .import_bytes(
                &rocx_io::FormatId::Dotx,
                &tpl_bytes,
                &rocx_io::ImportOptions {
                    source_path: Some(outside_tpl.clone()),
                    ..rocx_io::ImportOptions::default()
                },
            )
            .unwrap()
            .package;
        let mut att_store = rocx_store::TreePackageStore::new(attached_pkg);
        let _ = att_store.apply_style_op(StyleOp::DeleteStyle {
            style_id: "SandboxStyle".to_owned(),
        });
        attached_pkg = att_store.snapshot();
        let mut att_session = EditorSession::from_package(
            attached_pkg,
            None,
            SessionConfig {
                sandbox: sandbox.clone(),
                ..SessionConfig::default()
            },
        )
        .unwrap();
        let att_err = att_session
            .execute_command(CommandRequest::new(
                rocx_contracts::CommandId::new("file.updateAttachedTemplate").unwrap(),
                json!({ "confirm": true }),
            ))
            .expect_err("confirm=true cannot escape read sandbox");
        assert!(matches!(att_err, CommandError::SandboxViolation(_)));
        let dir_err = att_session
            .execute_command(CommandRequest::new(
                rocx_contracts::CommandId::new("file.updateAttachedTemplate").unwrap(),
                json!({ "templatesDir": outside_dir.to_string_lossy() }),
            ))
            .expect_err("outside templatesDir cannot escape read sandbox");
        assert!(matches!(dir_err, CommandError::SandboxViolation(_)));
    }

    #[test]
    fn shared_bounded_read_and_atomic_write_guards_enforce_limits_and_symlinks() {
        let root = TempDirGuard::new("shared_io_guards");
        let read_dir = root.path().join("read");
        let write_dir = root.path().join("write");
        let outside_dir = root.path().join("outside");
        std::fs::create_dir_all(&read_dir).expect("create read_dir");
        std::fs::create_dir_all(&write_dir).expect("create write_dir");
        std::fs::create_dir_all(&outside_dir).expect("create outside_dir");

        let sandbox = PathSandbox::confined(vec![read_dir.clone()], vec![write_dir.clone()]);
        let valid_in = read_dir.join("input.txt");
        std::fs::write(&valid_in, b"0123456789").expect("write valid input");

        let (resolved, read_bytes) = super::read_sandboxed_regular_file(&sandbox, &valid_in, 10)
            .expect("exact cap succeeds");
        assert_eq!(read_bytes, b"0123456789");
        assert!(resolved.ends_with("input.txt"));

        let over_err = super::read_sandboxed_regular_file(&sandbox, &valid_in, 9)
            .expect_err("oversized read must fail");
        assert!(matches!(
            over_err,
            CommandError::Engine(rocx_contracts::EngineError::ResourceLimitExceeded(_))
        ));

        let dir_err = super::read_sandboxed_regular_file(&sandbox, &read_dir, 100)
            .expect_err("root dir read must fail");
        assert!(matches!(dir_err, CommandError::SandboxViolation(_)));

        let sub_dir = read_dir.join("sub");
        std::fs::create_dir_all(&sub_dir).expect("create sub");
        let sub_err = super::read_bounded_regular_file(&sub_dir, 100)
            .expect_err("directory must fail non-regular check");
        assert!(matches!(
            sub_err,
            CommandError::Io(rocx_io::IoError::InvalidInput(_))
        ));

        let leaf_inside = read_dir.join("in_sandbox_link.txt");
        if create_file_symlink_if_supported(&valid_in, &leaf_inside) {
            let sym_err = super::read_sandboxed_regular_file(&sandbox, &leaf_inside, 100)
                .expect_err("in-sandbox leaf symlink must fail");
            assert!(matches!(sym_err, CommandError::SandboxViolation(_)));
        }

        let target = write_dir.join("nested/atomic.bin");
        let first = super::write_atomic_bytes(&sandbox, &target, b"v1").expect("atomic write v1");
        let second =
            super::write_atomic_bytes(&sandbox, &target, b"v2-longer").expect("atomic write v2");
        assert_eq!(first, second);
        assert_eq!(std::fs::read(&second).expect("read target"), b"v2-longer");
        let parent_entries: Vec<String> = std::fs::read_dir(second.parent().expect("parent"))
            .expect("read dir")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(parent_entries, vec!["atomic.bin".to_owned()]);

        let junc_write = write_dir.join("escape");
        create_dir_link(&outside_dir, &junc_write);
        let junc_err = super::write_atomic_bytes(&sandbox, &junc_write.join("x.bin"), b"bad")
            .expect_err("junction write must fail");
        assert!(matches!(junc_err, CommandError::SandboxViolation(_)));
        assert!(!outside_dir.join("x.bin").exists());
    }

    fn base64_decode_1x1_png() -> Vec<u8> {
        vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x04, 0x00, 0x00,
            0x00, 0xB5, 0x1C, 0x0C, 0x02, 0x00, 0x00, 0x00, 0x0B, 0x49, 0x44, 0x41, 0x54, 0x78,
            0xDA, 0x63, 0x64, 0x60, 0x00, 0x00, 0x00, 0x06, 0x00, 0x02, 0x30, 0x81, 0xD0, 0x2F,
            0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ]
    }
}
