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

#[test]
fn transfer_rejects_destination_without_parent_directory_instead_of_panicking() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("source.docx");
    fs::write(&src, b"payload").unwrap();
    let sandbox = PathSandbox::unrestricted();
    let err = transfer(&src, Path::new("/"), true, None, &sandbox, None)
        .expect_err("root destination must return error rather than panic");
    assert!(
        matches!(
            err.kind(),
            io::ErrorKind::InvalidInput | io::ErrorKind::AlreadyExists | io::ErrorKind::Other
        ),
        "unexpected error kind: {err:?}"
    );
}
