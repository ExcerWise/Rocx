//! File transfers for the desktop library. The history is local to this window.
//! Only completed changes enter history. Undo rechecks both paths before mutation.
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rocx_commands::PathSandbox;
use sha2::{Digest, Sha256};

use super::{is_link, is_supported_library_document, library_path_eq};

#[derive(Debug, PartialEq, Eq)]
struct Stamp {
    created: Option<SystemTime>,
    modified: SystemTime,
    len: u64,
    hash: [u8; 32],
    #[cfg(unix)]
    identity: (u64, u64),
}

impl Stamp {
    fn read(path: &Path) -> io::Result<Self> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_file() || is_link(&meta) || !is_supported_library_document(path) {
            return Err(io::Error::other("Expected a regular document"));
        }
        let mut file = File::open(path)?;
        let mut hash = Sha256::new();
        let mut buf = [0; 65536];
        loop {
            let count = file.read(&mut buf)?;
            if count == 0 {
                break;
            }
            hash.update(&buf[..count]);
        }
        Ok(Self {
            created: meta.created().ok(),
            modified: meta.modified()?,
            len: meta.len(),
            hash: hash.finalize().into(),
            #[cfg(unix)]
            identity: {
                use std::os::unix::fs::MetadataExt;
                (meta.dev(), meta.ino())
            },
        })
    }

    fn verify(&self, path: &Path) -> io::Result<()> {
        if *self == Self::read(path)? {
            Ok(())
        } else {
            Err(io::Error::other("File changed since the operation"))
        }
    }
}

#[derive(Debug)]
pub(crate) struct Transfer {
    pub from: PathBuf,
    pub to: PathBuf,
    pub copy: bool,
    stamp: Stamp,
}

fn validate<'a>(
    path: &'a Path,
    write: bool,
    sandbox: &PathSandbox,
    open: Option<&Path>,
) -> io::Result<&'a Path> {
    if !path.is_absolute() || !is_supported_library_document(path) {
        return Err(io::Error::other("Invalid document path"));
    }
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing directory"))?;
    sandbox.resolve_read_dir(dir).map_err(io::Error::other)?;
    if dir
        .ancestors()
        .any(|parent| fs::symlink_metadata(parent).map_or(true, |m| is_link(&m)))
    {
        return Err(io::Error::other("Folder link or unavailable folder"));
    }
    if write {
        if open.is_some_and(|p| library_path_eq(p, path)) {
            return Err(io::Error::other("Close the open document first"));
        }
        sandbox.resolve_write_path(path).map_err(io::Error::other)?;
    }
    Ok(dir)
}

fn transfer(
    from: &Path,
    to: &Path,
    copy: bool,
    expected: Option<&Stamp>,
    sandbox: &PathSandbox,
    open: Option<&Path>,
) -> io::Result<Stamp> {
    validate(from, !copy, sandbox, open)?;
    sandbox.resolve_read_path(from).map_err(io::Error::other)?;
    let dest_dir = validate(to, true, sandbox, open)?;
    if library_path_eq(from, to) || to.try_exists()? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Destination already exists",
        ));
    }
    let original = Stamp::read(from)?;
    if expected.is_some_and(|previous| previous != &original) {
        return Err(io::Error::other("Destination has changed"));
    }
    // A hard link preserves metadata on same-volume moves and fails on collisions.
    // Copy and cross-volume moves publish a verified temporary file without replacing anything.
    let linked = !copy && fs::hard_link(from, to).is_ok();
    if !linked {
        let mut temp = tempfile::NamedTempFile::new_in(dest_dir)?;
        let mut input = File::open(from)?;
        let meta = input.metadata()?;
        io::copy(&mut input, temp.as_file_mut())?;
        temp.as_file().set_modified(original.modified)?;
        temp.as_file().set_permissions(meta.permissions())?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(to).map_err(|e| e.error)?;
    }
    let stamp = Stamp::read(to)?;
    if stamp.hash != original.hash || stamp.len != original.len {
        let _ = fs::remove_file(to);
        return Err(io::Error::other(
            "Copy verification failed, source retained",
        ));
    }
    if !copy {
        original.verify(from)?;
        if let Err(err) = fs::remove_file(from) {
            if stamp.verify(to).is_ok() {
                let _ = fs::remove_file(to);
            }
            return Err(err);
        }
    }
    Ok(stamp)
}

pub(crate) enum Action {
    Drop {
        files: Vec<PathBuf>,
        folder: PathBuf,
        copy: bool,
    },
    Undo(Vec<Transfer>),
}

#[derive(Default)]
pub(crate) struct Outcome {
    pub history: Vec<Transfer>,
    pub changes: HashMap<String, Option<PathBuf>>,
    pub failures: usize,
    pub first_error: Option<String>,
}

impl Outcome {
    fn failed(&mut self, path: &Path, error: io::Error) {
        self.failures += 1;
        self.first_error
            .get_or_insert_with(|| format!("{} — {error}", path.display()));
    }
}

pub(crate) fn perform(action: Action, sandbox: &PathSandbox, open: Option<&Path>) -> Outcome {
    let mut result = Outcome::default();
    match action {
        Action::Drop {
            files,
            folder,
            copy,
        } => {
            for from in files {
                let Some(name) = from.file_name() else {
                    continue;
                };
                let to = folder.join(name);
                match transfer(&from, &to, copy, None, sandbox, open) {
                    Ok(stamp) => {
                        if !copy {
                            result
                                .changes
                                .insert(super::normalize_library_key(&from), Some(to.clone()));
                        }
                        result.history.push(Transfer {
                            from,
                            to,
                            copy,
                            stamp,
                        });
                    }
                    Err(error) => result.failed(&from, error),
                }
            }
        }
        Action::Undo(batch) => {
            for item in batch {
                let undo = if item.copy {
                    validate(&item.to, true, sandbox, open)
                        .and_then(|_| item.stamp.verify(&item.to))
                        .and_then(|_| fs::remove_file(&item.to))
                } else {
                    transfer(
                        &item.to,
                        &item.from,
                        false,
                        Some(&item.stamp),
                        sandbox,
                        open,
                    )
                    .map(|_| ())
                };
                match undo {
                    Ok(()) => {
                        result.changes.insert(
                            super::normalize_library_key(&item.to),
                            (!item.copy).then_some(item.from),
                        );
                    }
                    Err(error) => {
                        result.failed(&item.to, error);
                        result.history.push(item);
                    }
                }
            }
        }
    }
    result
}

pub(crate) fn update_paths(paths: &mut Vec<PathBuf>, changes: &HashMap<String, Option<PathBuf>>) {
    if changes.is_empty() || paths.is_empty() {
        return;
    }
    paths.retain_mut(|path| {
        if let Some(new) = changes.get(&super::normalize_library_key(path)) {
            if let Some(new) = new {
                *path = new.clone();
            } else {
                return false;
            }
        }
        true
    });
    let mut seen = std::collections::HashSet::new();
    paths.retain(|p| seen.insert(super::normalize_library_key(p)));
}

#[cfg(test)]
mod tests;
