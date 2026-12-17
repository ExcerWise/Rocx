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

fn validate(
    path: &Path,
    write: bool,
    sandbox: &PathSandbox,
    open: Option<&Path>,
) -> io::Result<()> {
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
    Ok(())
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
    validate(to, true, sandbox, open)?;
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
        let mut temp = tempfile::NamedTempFile::new_in(to.parent().unwrap())?;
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
mod tests {
    use super::*;

    fn drop_action(files: &[&Path], folder: &Path, copy: bool) -> Action {
        Action::Drop {
            files: files.iter().map(|p| p.to_path_buf()).collect(),
            folder: folder.to_owned(),
            copy,
        }
    }

    #[test]
    fn move_batch_preserves_collisions_and_undo_retries_only_conflicts() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        let folder = base.join("dest");
        fs::create_dir(&folder).unwrap();
        let paths = ["a.docx", "b.txt", "c.rtf"].map(|name| base.join(name));
        for file in &paths {
            fs::write(file, b"source").unwrap();
        }
        fs::write(folder.join("c.rtf"), b"keep").unwrap();
        let sandbox = PathSandbox::unrestricted();
        let result = perform(
            drop_action(&[&paths[0], &paths[1], &paths[2]], &folder, false),
            &sandbox,
            None,
        );
        assert_eq!(result.failures, 1, "{:?}", result.first_error);
        assert_eq!(result.history.len(), 2);
        assert!(!paths[0].exists());
        assert_eq!(fs::read(folder.join("c.rtf")).unwrap(), b"keep");
        let mut recent = paths.to_vec();
        update_paths(&mut recent, &result.changes);
        assert_eq!(recent[0], folder.join("a.docx"));
        fs::write(&paths[0], b"occupied").unwrap();
        let undo = perform(Action::Undo(result.history), &sandbox, None);
        assert_eq!(undo.history.len(), 1);
        assert_eq!(fs::read(&paths[0]).unwrap(), b"occupied");
        assert_eq!(fs::read(&paths[1]).unwrap(), b"source");
        fs::remove_file(&paths[0]).unwrap();
        let retry = perform(Action::Undo(undo.history), &sandbox, None);
        assert!(retry.history.is_empty());
        assert_eq!(fs::read(&paths[0]).unwrap(), b"source");
    }

    #[test]
    fn batch_copy_undo_removes_only_unchanged_files_after_a_rescan() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("dest");
        fs::create_dir(&folder).unwrap();
        let sources = ["report.docx", "notes.md"].map(|name| tmp.path().join(name));
        for file in &sources {
            fs::write(file, b"source").unwrap();
        }
        let sandbox = PathSandbox::unrestricted();
        let copied = perform(
            drop_action(&[&sources[0], &sources[1]], &folder, true),
            &sandbox,
            None,
        );
        assert_eq!(copied.history.len(), 2);
        let scan = super::super::scan_library_folders(std::slice::from_ref(&folder), &sandbox);
        assert_eq!(scan[0].direct_documents.len(), 2);
        let edited = folder.join("notes.md");
        fs::write(&edited, b"edited").unwrap();
        let undo = perform(Action::Undo(copied.history), &sandbox, None);
        assert_eq!(undo.failures, 1);
        assert_eq!(undo.history.len(), 1);
        assert_eq!(fs::read(edited).unwrap(), b"edited");
        assert!(!folder.join("report.docx").exists());
        for file in sources {
            assert_eq!(fs::read(file).unwrap(), b"source");
        }
    }

    #[test]
    fn move_round_trip_between_system_temp_and_build_volume() {
        // On split-drive builds this exercises both directions of the copy fallback.
        let tmp = tempfile::tempdir().unwrap();
        let binary = std::env::current_exe().unwrap();
        let Ok(dest) = tempfile::tempdir_in(binary.parent().unwrap()) else {
            // Some test runners keep their binaries in a read-only directory.
            return;
        };
        let src = tmp.path().join("Résumé.docx");
        let target = dest.path().join("Résumé.docx");
        let data = vec![0x42; 130_000];
        fs::write(&src, &data).unwrap();
        let sandbox = PathSandbox::unrestricted();
        let moved = perform(drop_action(&[&src], dest.path(), false), &sandbox, None);
        assert_eq!(moved.failures, 0, "{:?}", moved.first_error);
        assert!(!src.exists());
        assert_eq!(fs::read(&target).unwrap(), data);
        let undo = perform(Action::Undo(moved.history), &sandbox, None);
        assert_eq!(undo.failures, 0, "{:?}", undo.first_error);
        assert_eq!(fs::read(src).unwrap(), data);
        assert!(!target.exists());
    }

    #[test]
    fn copy_undo_respects_changed_files_and_open_documents() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("one.md");
        let dir = tmp.path().join("dest");
        fs::create_dir(&dir).unwrap();
        fs::write(&src, b"hello").unwrap();
        let dest = dir.join("one.md");
        let sandbox = PathSandbox::unrestricted();
        let result = perform(drop_action(&[&src], &dir, true), &sandbox, None);
        assert_eq!(result.failures, 0, "{:?}", result.first_error);
        let busy = perform(Action::Undo(result.history), &sandbox, Some(&dest));
        assert_eq!(busy.failures, 1);
        let done = perform(Action::Undo(busy.history), &sandbox, None);
        assert!(!dest.exists());
        assert_eq!(fs::read(&src).unwrap(), b"hello");
        let mut recent = vec![dest.clone()];
        update_paths(&mut recent, &done.changes);
        assert!(recent.is_empty());
        let again = perform(drop_action(&[&src], &dir, true), &sandbox, None);
        fs::write(&dest, b"world").unwrap();
        let changed = perform(Action::Undo(again.history), &sandbox, None);
        assert_eq!(changed.failures, 1);
        assert_eq!(fs::read(dest).unwrap(), b"world");
    }

    #[test]
    fn transfer_rejects_same_folder_read_only_sandbox_and_open_source() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("one.docx");
        let dir = tmp.path().join("dest");
        fs::create_dir(&dir).unwrap();
        fs::write(&src, b"hello").unwrap();
        let read_only = PathSandbox::confined(vec![tmp.path().to_owned()], vec![]);
        let sandbox = PathSandbox::unrestricted();
        for (target, policy, open) in [
            (tmp.path(), &sandbox, None),
            (dir.as_path(), &read_only, None),
            (dir.as_path(), &sandbox, Some(src.as_path())),
        ] {
            let result = perform(drop_action(&[&src], target, false), policy, open);
            assert_eq!(result.failures, 1);
            assert!(result.history.is_empty());
        }
        assert!(src.is_file());
        assert!(!dir.join("one.docx").exists());
    }
}
