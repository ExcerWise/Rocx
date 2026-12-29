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
    is_reserved_dos_stem(stem)
}

/// Returns `true` when `stem` matches a reserved Windows DOS device name (`CON`, `PRN`, `AUX`,
/// `NUL`, `COM1`..`COM9`, `LPT1`..`LPT9`, case-insensitively).
#[must_use]
pub fn is_reserved_dos_stem(stem: &str) -> bool {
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

/// Strips a Windows `\\?\` verbatim disk prefix from short paths (`< 248` chars) for display and
/// legacy API interoperability; returns `path` unchanged on non-Windows platforms or long paths.
#[must_use]
pub fn strip_verbatim_disk_prefix(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(Component::Prefix(prefix)) = path.components().next()
            && matches!(prefix.kind(), Prefix::VerbatimDisk(_))
            && let Some(s) = path.to_str()
            && s.len() < 248
            && let Some(rest) = s.strip_prefix(r"\\?\")
        {
            return PathBuf::from(rest);
        }
    }
    path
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
    write_atomic_bytes_with_replace(sandbox, raw_path, bytes, true)
}
pub(crate) fn write_atomic_bytes_with_replace(
    sandbox: &PathSandbox,
    raw_path: &Path,
    bytes: &[u8],
    replace: bool,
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
    write_atomic_via_sibling_temp(&canon_parent, &final_target, bytes, replace)?;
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
    replace: bool,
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
            Ok(file) => {
                return write_temp_and_rename(file, &tmp_path, final_target, bytes, replace);
            }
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
    replace: bool,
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
    if !replace {
        // Publishing a complete sibling via a hard link is atomic and never replaces
        // a file created after preview. Unsupported filesystems fail closed.
        std::fs::hard_link(tmp_path, final_target).map_err(|err| {
            CommandError::Io(IoError::InvalidInput(format!(
                "unable to create `{}`: {err}",
                final_target.display()
            )))
        })?;
        return Ok(());
    }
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
mod tests;
