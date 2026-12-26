use super::*;

/// Normalizes a path into a canonical comparison key (case-insensitive on Windows).
#[must_use]
pub fn normalize_library_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    let unified = if cfg!(windows) {
        trimmed.replace('/', "\\").to_lowercase()
    } else {
        trimmed.to_owned()
    };
    strip_trailing_sep(&unified)
}

pub(super) fn strip_trailing_sep(s: &str) -> String {
    if cfg!(windows) {
        // Keep drive roots like `c:\` intact.
        if s.len() <= 3 && s.as_bytes().get(1) == Some(&b':') {
            return s.to_owned();
        }
        s.trim_end_matches('\\').to_owned()
    } else if s == "/" {
        "/".to_owned()
    } else {
        s.trim_end_matches('/').to_owned()
    }
}

/// Returns `true` when two paths refer to the same library entry.
#[must_use]
pub fn library_path_eq(a: &Path, b: &Path) -> bool {
    normalize_library_key(a) == normalize_library_key(b)
}

/// Returns `true` when `candidate` equals `root` or lies inside `root`.
#[must_use]
pub fn is_path_under_root(candidate: &Path, root: &Path) -> bool {
    let cand_key = normalize_library_key(candidate);
    let root_key = normalize_library_key(root);
    if cand_key == root_key {
        return true;
    }
    let sep = if cfg!(windows) { '\\' } else { '/' };
    let prefix = if root_key.ends_with(sep) {
        root_key
    } else {
        format!("{root_key}{sep}")
    };
    cand_key.starts_with(&prefix)
}

/// Only prune paths when the OS reports absence and an accessible directory
/// confirms the volume is still mounted. Never infer absence from a sandbox denial.
pub fn confirmed_missing(path: &Path, sandbox: &PathSandbox) -> bool {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    if sandbox.is_confined() {
        if !sandbox
            .read_roots()
            .iter()
            .any(|root| path.starts_with(root))
        {
            return false;
        }
    } else if sandbox.resolve_read_path(path).is_err() {
        return false;
    }
    for ancestor in path.ancestors() {
        match std::fs::symlink_metadata(ancestor) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Ok(meta) => {
                return ancestor != path
                    && meta.is_dir()
                    && !is_link(&meta)
                    && sandbox.resolve_read_dir(ancestor).is_ok();
            }
            Err(_) => return false,
        }
    }
    false
}

/// Remove a section in the context of its configured root, without changing
/// independently configured roots that cover the same directory.
pub fn remove_library_section(
    settings: &mut DocumentLibrarySettings,
    root: &Path,
    folder: &Path,
) -> bool {
    if library_path_eq(root, folder) {
        return remove_library_folder(settings, root);
    }
    let Ok(relative) = folder.strip_prefix(root) else {
        return false;
    };
    if !folder_list_contains(&settings.folders, root)
        || !relative
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        || settings
            .excluded_subfolders
            .iter()
            .any(|(r, sub)| library_path_eq(root, r) && is_path_under_root(relative, sub))
    {
        return false;
    }
    settings
        .excluded_subfolders
        .push((root.to_owned(), relative.to_owned()));
    true
}

/// Adds `folder` to `settings.folders` if not already present and within `MAX_DOCUMENT_LIBRARY_FOLDERS`.
pub fn add_library_folder(settings: &mut DocumentLibrarySettings, folder: PathBuf) -> bool {
    let before = settings.excluded_subfolders.len();
    settings
        .excluded_subfolders
        .retain(|(root, relative)| !library_path_eq(&root.join(relative), &folder));
    if before != settings.excluded_subfolders.len() {
        return true;
    }
    if settings.folders.len() >= MAX_DOCUMENT_LIBRARY_FOLDERS {
        return false;
    }
    if settings
        .folders
        .iter()
        .any(|existing| library_path_eq(existing, &folder))
    {
        return false;
    }
    settings.folders.push(folder);
    true
}

/// Removes `folder` from `settings.folders` and cleans up orphaned hidden entries under it.
pub fn remove_library_folder(settings: &mut DocumentLibrarySettings, folder: &Path) -> bool {
    let before = settings.folders.len();
    settings
        .folders
        .retain(|existing| !library_path_eq(existing, folder));
    if settings.folders.len() == before {
        return false;
    }
    settings
        .excluded_subfolders
        .retain(|(root, _)| !library_path_eq(root, folder));
    let remaining = settings.folders.clone();
    settings.hidden_documents.retain(|doc| {
        !is_path_under_root(doc, folder) || remaining.iter().any(|r| is_path_under_root(doc, r))
    });
    settings.show_hidden_folders.retain(|sec| {
        !is_path_under_root(sec, folder) || remaining.iter().any(|r| is_path_under_root(sec, r))
    });
    settings.collapsed_folders.retain(|sec| {
        !is_path_under_root(sec, folder) || remaining.iter().any(|r| is_path_under_root(sec, r))
    });
    true
}

pub(super) fn folder_list_contains(list: &[PathBuf], folder: &Path) -> bool {
    list.iter()
        .any(|existing| library_path_eq(existing, folder))
}

pub(super) fn toggle_bounded_folder_flag(
    list: &mut Vec<PathBuf>,
    folder: &Path,
    cap: usize,
) -> bool {
    if let Some(pos) = list
        .iter()
        .position(|existing| library_path_eq(existing, folder))
    {
        list.remove(pos);
        false
    } else {
        if cap == 0 {
            return false;
        }
        if list.len() >= cap {
            list.remove(0);
        }
        list.push(folder.to_path_buf());
        true
    }
}

/// Returns `true` when "Show Hidden" is enabled for `folder`.
#[must_use]
pub fn is_folder_showing_hidden(settings: &DocumentLibrarySettings, folder: &Path) -> bool {
    folder_list_contains(&settings.show_hidden_folders, folder)
}

/// Toggles "Show Hidden" for `folder` and returns the new boolean state.
pub fn toggle_folder_show_hidden(settings: &mut DocumentLibrarySettings, folder: &Path) -> bool {
    toggle_bounded_folder_flag(
        &mut settings.show_hidden_folders,
        folder,
        MAX_DOCUMENT_LIBRARY_SHOW_HIDDEN_SECTIONS,
    )
}

/// Returns `true` when tree section/subsection `folder` is collapsed.
#[must_use]
pub fn is_folder_collapsed(settings: &DocumentLibrarySettings, folder: &Path) -> bool {
    folder_list_contains(&settings.collapsed_folders, folder)
}

/// Toggles collapsed state for tree section/subsection `folder` and returns the new boolean state.
pub fn toggle_folder_collapsed(settings: &mut DocumentLibrarySettings, folder: &Path) -> bool {
    toggle_bounded_folder_flag(
        &mut settings.collapsed_folders,
        folder,
        MAX_DOCUMENT_LIBRARY_SHOW_HIDDEN_SECTIONS,
    )
}

/// Returns `true` when `path` is hidden in the Document Library.
#[must_use]
pub fn is_document_hidden(settings: &DocumentLibrarySettings, path: &Path) -> bool {
    settings
        .hidden_documents
        .iter()
        .any(|existing| library_path_eq(existing, path))
}

/// Marks every path in `paths` as hidden, respecting `MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS`.
pub fn hide_documents(settings: &mut DocumentLibrarySettings, paths: &[PathBuf]) -> usize {
    let mut added = 0usize;
    for path in paths {
        if settings.hidden_documents.len() >= MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS {
            break;
        }
        if !is_document_hidden(settings, path) {
            settings.hidden_documents.push(path.clone());
            added += 1;
        }
    }
    added
}

/// Unhides every path in `paths`.
pub fn show_documents(settings: &mut DocumentLibrarySettings, paths: &[PathBuf]) -> usize {
    let before = settings.hidden_documents.len();
    settings
        .hidden_documents
        .retain(|existing| !paths.iter().any(|target| library_path_eq(existing, target)));
    before.saturating_sub(settings.hidden_documents.len())
}

/// Returns `(can_hide, can_show)` for the current context-menu selection.
#[must_use]
pub fn context_menu_visibility_actions(
    settings: &DocumentLibrarySettings,
    selected: &[PathBuf],
) -> (bool, bool) {
    let mut any_visible = false;
    let mut any_hidden = false;
    for path in selected {
        if is_document_hidden(settings, path) {
            any_hidden = true;
        } else {
            any_visible = true;
        }
    }
    (any_visible, any_hidden)
}

/// Returns `true` when `path` has a supported document extension and is not an Office lock temp file.
#[must_use]
pub fn is_supported_library_document(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if name.starts_with("~$") || name.starts_with('.') {
        return false;
    }
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    rocx_io::registry::DOCUMENT_EXTENSIONS
        .iter()
        .any(|allowed| ext.eq_ignore_ascii_case(allowed))
}

pub(super) fn is_readable_non_symlink_dir(dir: &Path, sandbox: &PathSandbox) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    if is_link(&meta) || !meta.is_dir() {
        return false;
    }
    sandbox.resolve_read_dir(dir).is_ok()
}

pub(super) fn sort_paths_by_filename(paths: &mut [PathBuf]) {
    paths.sort_by_cached_key(|path| (lowercase_filename(path), path.clone()));
}

pub(super) fn lowercase_filename(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}

pub(super) fn scanned_meta_from_fs(meta: &std::fs::Metadata) -> ScannedLibraryDocumentMeta {
    let modified_secs =
        meta.modified()
            .ok()
            .and_then(|mtime| match mtime.duration_since(std::time::UNIX_EPOCH) {
                Ok(dur) => i64::try_from(dur.as_secs()).ok(),
                Err(err) => i64::try_from(err.duration().as_secs())
                    .ok()
                    .map(i64::saturating_neg),
            });
    ScannedLibraryDocumentMeta {
        modified_secs,
        byte_len: Some(meta.len()),
    }
}

enum SortKeyValue {
    Filename,
    Date(Option<i64>),
    Size(Option<u64>),
    Status(Option<String>),
    Tags(Option<String>),
}

fn normalized_status(meta: Option<&EditionLibraryDocumentMeta>) -> Option<String> {
    meta?
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
}

fn normalized_tags_key(meta: Option<&EditionLibraryDocumentMeta>) -> Option<String> {
    let mut tags: Vec<String> = meta?
        .tags
        .iter()
        .map(|tag| tag.trim().to_lowercase())
        .filter(|tag| !tag.is_empty())
        .collect();
    if tags.is_empty() {
        return None;
    }
    tags.sort();
    Some(tags.join(", "))
}

fn build_sort_key_value(
    field: DocumentLibrarySortField,
    path: &Path,
    file_meta: &BTreeMap<PathBuf, ScannedLibraryDocumentMeta>,
    edition_meta: &BTreeMap<PathBuf, EditionLibraryDocumentMeta>,
) -> SortKeyValue {
    match field {
        DocumentLibrarySortField::Filename => SortKeyValue::Filename,
        DocumentLibrarySortField::Date => {
            SortKeyValue::Date(file_meta.get(path).and_then(|m| m.modified_secs))
        }
        DocumentLibrarySortField::Size => {
            SortKeyValue::Size(file_meta.get(path).and_then(|m| m.byte_len))
        }
        DocumentLibrarySortField::Status => {
            SortKeyValue::Status(normalized_status(edition_meta.get(path)))
        }
        DocumentLibrarySortField::Tags => {
            SortKeyValue::Tags(normalized_tags_key(edition_meta.get(path)))
        }
    }
}

fn apply_direction(
    ord: std::cmp::Ordering,
    direction: DocumentLibrarySortDirection,
) -> std::cmp::Ordering {
    match direction {
        DocumentLibrarySortDirection::Ascending => ord,
        DocumentLibrarySortDirection::Descending => ord.reverse(),
    }
}

fn cmp_opt_missing_last<T: Ord>(
    a: Option<&T>,
    b: Option<&T>,
    direction: DocumentLibrarySortDirection,
) -> std::cmp::Ordering {
    match (a, b) {
        (Some(x), Some(y)) => apply_direction(x.cmp(y), direction),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

fn cmp_sort_value(
    a: &SortKeyValue,
    b: &SortKeyValue,
    direction: DocumentLibrarySortDirection,
) -> std::cmp::Ordering {
    match (a, b) {
        (SortKeyValue::Date(x), SortKeyValue::Date(y)) => {
            cmp_opt_missing_last(x.as_ref(), y.as_ref(), direction)
        }
        (SortKeyValue::Size(x), SortKeyValue::Size(y)) => {
            cmp_opt_missing_last(x.as_ref(), y.as_ref(), direction)
        }
        (SortKeyValue::Status(x), SortKeyValue::Status(y))
        | (SortKeyValue::Tags(x), SortKeyValue::Tags(y)) => {
            cmp_opt_missing_last(x.as_ref(), y.as_ref(), direction)
        }
        _ => std::cmp::Ordering::Equal,
    }
}

/// Sorts document paths in place using `field`, `direction`, and available metadata.
///
/// Missing (`None` or empty) values for `Date`, `Size`, `Status`, and `Tags` always sort last
/// regardless of direction. `Status` and `Tags` fall back to `Filename` when
/// `supports_status_tags` is `false`.
pub fn sort_library_paths(
    paths: &mut [PathBuf],
    field: DocumentLibrarySortField,
    direction: DocumentLibrarySortDirection,
    supports_status_tags: bool,
    file_meta: &BTreeMap<PathBuf, ScannedLibraryDocumentMeta>,
    edition_meta: &BTreeMap<PathBuf, EditionLibraryDocumentMeta>,
) {
    if paths.len() <= 1 {
        return;
    }
    let effective = field.effective_for_edition(supports_status_tags);
    let mut keyed: Vec<(PathBuf, String, SortKeyValue)> = paths
        .iter()
        .map(|path| {
            let name = lowercase_filename(path);
            let value = build_sort_key_value(effective, path, file_meta, edition_meta);
            (path.clone(), name, value)
        })
        .collect();
    keyed.sort_by(|(pa, na, va), (pb, nb, vb)| {
        let primary = if effective == DocumentLibrarySortField::Filename {
            apply_direction(na.cmp(nb), direction)
        } else {
            cmp_sort_value(va, vb, direction).then_with(|| na.cmp(nb))
        };
        primary.then_with(|| pa.cmp(pb))
    });
    for (dst, (src, _, _)) in paths.iter_mut().zip(keyed) {
        *dst = src;
    }
}

pub(super) fn is_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Directory junctions can introduce cycles even when is_symlink is false.
        const REPARSE_POINT: u32 = 0x400;
        if meta.is_dir() && meta.file_attributes() & REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

/// Depth-first, iterative traversal. Children are pushed in reverse display order.
/// A folder with no direct documents still groups its non-empty descendants.
pub fn scan_library_with_progress(
    roots: &[PathBuf],
    sandbox: &PathSandbox,
    progress: &LibraryScanProgress,
) -> Vec<ScannedLibraryRoot> {
    scan_library_with_exclusions(roots, &[], sandbox, progress)
}

pub fn scan_library_with_exclusions(
    roots: &[PathBuf],
    excluded: &[(PathBuf, PathBuf)],
    sandbox: &PathSandbox,
    progress: &LibraryScanProgress,
) -> Vec<ScannedLibraryRoot> {
    let mut out = Vec::new();
    for root in roots {
        let skipped: HashSet<_> = excluded
            .iter()
            .filter(|(owner, _)| library_path_eq(owner, root))
            .map(|(_, relative)| normalize_library_key(&root.join(relative)))
            .collect();
        let mut result = ScannedLibraryRoot {
            root_path: root.clone(),
            unavailable: false,
            direct_documents: Vec::new(),
            subfolders: Vec::new(),
            document_meta: BTreeMap::new(),
        };
        let mut pending = vec![(root.clone(), 0usize)];
        let mut ancestors: Vec<usize> = Vec::new();
        while let Some((dir, depth)) = pending.pop() {
            if progress.cancelled.load(Ordering::Relaxed) {
                return Vec::new();
            }
            if !is_readable_non_symlink_dir(&dir, sandbox) {
                result.unavailable |= depth == 0;
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                result.unavailable |= depth == 0;
                continue;
            };
            progress.folders.fetch_add(1, Ordering::Relaxed);
            let mut files = Vec::new();
            let mut children = Vec::new();
            for entry in entries.flatten() {
                if progress.cancelled.load(Ordering::Relaxed) {
                    return Vec::new();
                }
                let Ok(meta) = entry.metadata() else { continue };
                if is_link(&meta) {
                    continue;
                }
                let path = entry.path();
                if meta.is_dir() {
                    if !entry.file_name().to_string_lossy().starts_with('.')
                        && (skipped.is_empty() || !skipped.contains(&normalize_library_key(&path)))
                    {
                        children.push(path);
                    }
                } else if meta.is_file()
                    && is_supported_library_document(&path)
                    && (!sandbox.is_confined() || sandbox.resolve_read_path(&path).is_ok())
                {
                    result
                        .document_meta
                        .insert(path.clone(), scanned_meta_from_fs(&meta));
                    files.push(path);
                    progress.documents.fetch_add(1, Ordering::Relaxed);
                }
            }
            sort_paths_by_filename(&mut files);
            sort_paths_by_filename(&mut children);
            pending.extend(children.into_iter().rev().map(|path| (path, depth + 1)));
            if depth == 0 {
                result.direct_documents = files;
                continue;
            }
            ancestors.truncate(depth - 1);
            for &index in &ancestors {
                result.subfolders[index].total_documents += files.len();
            }
            ancestors.push(result.subfolders.len());
            result.subfolders.push(ScannedSubfolder {
                relative_label: dir
                    .strip_prefix(root)
                    .unwrap_or(&dir)
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/"),
                folder_path: dir,
                depth,
                total_documents: files.len(),
                documents: files,
            });
        }
        result.subfolders.retain(|sub| sub.total_documents > 0);
        out.push(result);
    }
    out
}

#[must_use]
pub fn scan_library_folders(roots: &[PathBuf], sandbox: &PathSandbox) -> Vec<ScannedLibraryRoot> {
    scan_library_with_progress(roots, sandbox, &LibraryScanProgress::default())
}

/// Checks each folder's file count, immediate subdirectories, and file `(mtime, len)` metadata.
/// Returns `(updated_roots, any_changed)` while preserving unchanged roots and folder lists verbatim.
pub fn reconcile_library_roots_quick(
    previous: &[ScannedLibraryRoot],
    roots: &[PathBuf],
    excluded: &[(PathBuf, PathBuf)],
    sandbox: &PathSandbox,
    progress: &LibraryScanProgress,
) -> (Vec<ScannedLibraryRoot>, bool) {
    let mut out = Vec::with_capacity(roots.len());
    let mut any_changed = previous.len() != roots.len();
    for root in roots {
        if progress.cancelled.load(Ordering::Relaxed) {
            return (Vec::new(), false);
        }
        let Some(prev) = previous
            .iter()
            .find(|r| library_path_eq(&r.root_path, root))
        else {
            any_changed = true;
            let mut scanned = scan_library_with_exclusions(
                std::slice::from_ref(root),
                excluded,
                sandbox,
                progress,
            );
            if progress.cancelled.load(Ordering::Relaxed) {
                return (Vec::new(), false);
            }
            if let Some(item) = scanned.pop() {
                out.push(item);
            }
            continue;
        };
        if prev.unavailable {
            any_changed = true;
            let mut scanned = scan_library_with_exclusions(
                std::slice::from_ref(root),
                excluded,
                sandbox,
                progress,
            );
            if progress.cancelled.load(Ordering::Relaxed) {
                return (Vec::new(), false);
            }
            if let Some(item) = scanned.pop() {
                out.push(item);
            }
            continue;
        }
        let (reconciled, changed) = reconcile_single_root(prev, excluded, sandbox, progress);
        if progress.cancelled.load(Ordering::Relaxed) {
            return (Vec::new(), false);
        }
        if changed {
            any_changed = true;
        }
        out.push(reconciled);
    }
    (out, any_changed)
}

fn reconcile_single_root(
    prev: &ScannedLibraryRoot,
    excluded: &[(PathBuf, PathBuf)],
    sandbox: &PathSandbox,
    progress: &LibraryScanProgress,
) -> (ScannedLibraryRoot, bool) {
    let root = &prev.root_path;
    let skipped: HashSet<_> = excluded
        .iter()
        .filter(|(owner, _)| library_path_eq(owner, root))
        .map(|(_, relative)| normalize_library_key(&root.join(relative)))
        .collect();
    let known_subfolders: HashMap<String, &ScannedSubfolder> = prev
        .subfolders
        .iter()
        .map(|sub| (normalize_library_key(&sub.folder_path), sub))
        .collect();

    let mut result = ScannedLibraryRoot {
        root_path: root.clone(),
        unavailable: false,
        direct_documents: Vec::new(),
        subfolders: Vec::new(),
        document_meta: BTreeMap::new(),
    };
    let mut pending = vec![(root.clone(), 0usize)];
    let mut ancestors: Vec<usize> = Vec::new();
    let mut changed = false;
    let mut seen_non_empty_subs = 0usize;

    while let Some((dir, depth)) = pending.pop() {
        if progress.cancelled.load(Ordering::Relaxed) {
            return (prev.clone(), false);
        }
        if !is_readable_non_symlink_dir(&dir, sandbox) {
            if depth == 0 {
                result.unavailable = true;
                changed = true;
            }
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            if depth == 0 {
                result.unavailable = true;
                changed = true;
            }
            continue;
        };
        progress.folders.fetch_add(1, Ordering::Relaxed);
        let dir_key = normalize_library_key(&dir);
        let known_files: &[PathBuf] = if depth == 0 {
            prev.direct_documents.as_slice()
        } else {
            known_subfolders
                .get(&dir_key)
                .map_or(&[], |s| s.documents.as_slice())
        };
        let mut children = Vec::new();
        let mut raw_files: Vec<(PathBuf, ScannedLibraryDocumentMeta)> = Vec::new();
        let mut dir_changed = false;

        for entry in entries.flatten() {
            if progress.cancelled.load(Ordering::Relaxed) {
                return (prev.clone(), false);
            }
            let Ok(meta) = entry.metadata() else { continue };
            if is_link(&meta) {
                continue;
            }
            let path = entry.path();
            if meta.is_dir() {
                if !entry.file_name().to_string_lossy().starts_with('.')
                    && (skipped.is_empty() || !skipped.contains(&normalize_library_key(&path)))
                {
                    children.push(path);
                }
            } else if meta.is_file()
                && is_supported_library_document(&path)
                && (!sandbox.is_confined() || sandbox.resolve_read_path(&path).is_ok())
            {
                let fs_meta = scanned_meta_from_fs(&meta);
                if prev.document_meta.get(&path) != Some(&fs_meta) {
                    dir_changed = true;
                }
                raw_files.push((path, fs_meta));
                progress.documents.fetch_add(1, Ordering::Relaxed);
            }
        }
        if raw_files.len() != known_files.len() {
            dir_changed = true;
        }
        let files = if !dir_changed && !known_files.is_empty() {
            for (path, fs_meta) in raw_files {
                result.document_meta.insert(path, fs_meta);
            }
            known_files.to_vec()
        } else if !dir_changed && raw_files.is_empty() {
            Vec::new()
        } else {
            changed = true;
            let mut paths = Vec::with_capacity(raw_files.len());
            for (path, fs_meta) in raw_files {
                result.document_meta.insert(path.clone(), fs_meta);
                paths.push(path);
            }
            sort_paths_by_filename(&mut paths);
            paths
        };
        sort_paths_by_filename(&mut children);
        pending.extend(children.into_iter().rev().map(|path| (path, depth + 1)));
        if depth == 0 {
            result.direct_documents = files;
            continue;
        }
        ancestors.truncate(depth - 1);
        for &index in &ancestors {
            result.subfolders[index].total_documents += files.len();
        }
        ancestors.push(result.subfolders.len());
        if !files.is_empty() {
            seen_non_empty_subs += 1;
        }
        result.subfolders.push(ScannedSubfolder {
            relative_label: dir
                .strip_prefix(root)
                .unwrap_or(&dir)
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/"),
            folder_path: dir,
            depth,
            total_documents: files.len(),
            documents: files,
        });
    }
    result.subfolders.retain(|sub| sub.total_documents > 0);
    if !changed
        && (seen_non_empty_subs != prev.subfolders.len()
            || result.subfolders.len() != prev.subfolders.len())
    {
        changed = true;
    }
    if changed {
        (result, true)
    } else {
        (prev.clone(), false)
    }
}

/// Compiles a case-insensitive literal or regex expression for Document Library filtering.
pub fn compile_library_matcher(
    query: &str,
    use_regex: bool,
) -> Result<Option<CompiledRegex>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mode = if use_regex {
        FindMatchMode::Regex
    } else {
        FindMatchMode::Literal
    };
    CompiledRegex::compile(trimmed, mode, false)
        .map(Some)
        .map_err(|err| err.to_string())
}

/// Returns `true` when `matcher` matches anywhere inside `text` within bounded regex steps.
#[must_use]
pub fn matcher_matches_text(matcher: &CompiledRegex, text: &str) -> bool {
    let mut steps = 0usize;
    matches!(
        matcher.find_iter_bounded(text, 1, &mut steps),
        Ok((hits, _)) if !hits.is_empty()
    )
}

pub(super) fn match_or_extract_document_text(
    path: &Path,
    matcher: &CompiledRegex,
    sandbox: &PathSandbox,
    text_cache: &Mutex<LibraryTextCache>,
) -> bool {
    let cached = probe_template_preview_key(path, sandbox)
        .ok()
        .and_then(|key| {
            let mut guard = text_cache.lock().ok()?;
            guard
                .get_and_touch(&key)
                .map(|text| matcher_matches_text(matcher, text))
        });
    if let Some(hit) = cached {
        return hit;
    }
    let Ok((key, text)) = extract_document_searchable_text(path, sandbox) else {
        return false;
    };
    let hit = matcher_matches_text(matcher, &text);
    if let Ok(mut guard) = text_cache.lock() {
        guard.insert(key, text);
    }
    hit
}

/// Searches documents in `paths[start_idx..]` until `budget` elapses (at least one file when non-empty).
///
/// Returns `(next_cursor, matched_paths_in_batch)`.
pub fn search_library_content_batch(
    paths: &[PathBuf],
    start_idx: usize,
    matcher: &CompiledRegex,
    sandbox: &PathSandbox,
    text_cache: &Mutex<LibraryTextCache>,
    budget: Duration,
) -> (usize, Vec<PathBuf>) {
    if start_idx >= paths.len() {
        return (paths.len(), Vec::new());
    }
    let started = Instant::now();
    let mut cursor = start_idx;
    let mut matched = Vec::new();
    while cursor < paths.len() {
        if match_or_extract_document_text(&paths[cursor], matcher, sandbox, text_cache) {
            matched.push(paths[cursor].clone());
        }
        cursor += 1;
        if started.elapsed() >= budget {
            break;
        }
    }
    (cursor, matched)
}

/// Extracts bounded UTF-8 searchable text from `path` subject to `sandbox` and symlink checks.
pub fn extract_document_searchable_text(
    path: &Path,
    sandbox: &PathSandbox,
) -> Result<(TemplatePreviewKey, String), String> {
    let key = probe_template_preview_key(path, sandbox)?;
    if key.byte_len > MAX_LIBRARY_CONTENT_SCAN_BYTES as u64 {
        return Err(format!(
            "document `{}` exceeds content search cap",
            path.display()
        ));
    }
    let resolved = sandbox.resolve_read_path(path).map_err(|e| e.to_string())?;
    let file = File::open(&resolved).map_err(|e| e.to_string())?;
    let cap_hint = usize::try_from(key.byte_len)
        .unwrap_or(0)
        .min(MAX_LIBRARY_CONTENT_SCAN_BYTES);
    let mut bytes = Vec::with_capacity(cap_hint);
    let read_limit =
        u64::try_from(MAX_LIBRARY_CONTENT_SCAN_BYTES.saturating_add(1)).unwrap_or(u64::MAX);
    file.take(read_limit)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_LIBRARY_CONTENT_SCAN_BYTES {
        return Err(format!(
            "document `{}` exceeds content search cap",
            path.display()
        ));
    }

    let ext = path.extension().and_then(|s| s.to_str());
    let text = extract_text_from_bytes(&bytes, ext)?;
    Ok((key, text))
}

pub(super) fn extract_text_from_bytes(bytes: &[u8], ext: Option<&str>) -> Result<String, String> {
    if ext.is_some_and(|e| {
        e.eq_ignore_ascii_case("txt")
            || e.eq_ignore_ascii_case("md")
            || e.eq_ignore_ascii_case("markdown")
            || e.eq_ignore_ascii_case("html")
            || e.eq_ignore_ascii_case("htm")
    }) {
        let raw = String::from_utf8_lossy(bytes);
        return Ok(raw.strip_prefix('\u{FEFF}').unwrap_or(&raw).to_owned());
    }

    let mut limits = ResourceLimits::DEFAULT;
    limits.max_package_bytes = limits.max_package_bytes.min(MAX_LIBRARY_CONTENT_SCAN_BYTES);
    let package =
        if ext.is_some_and(|e| e.eq_ignore_ascii_case("docx") || e.eq_ignore_ascii_case("dotx")) {
            let (pkg, _) = OoxmlPackage::from_bytes(bytes, &limits).map_err(|e| e.to_string())?;
            pkg
        } else {
            let registry = FormatRegistry::with_builtin_codecs();
            let opts = ImportOptions {
                limits,
                template_open_mode: TemplateOpenMode::EditTemplate,
                ..ImportOptions::default()
            };
            registry
                .import_with_auto_detect(bytes, ext, None, &opts)
                .map_err(|e| e.to_string())?
                .package
        };

    let artifact = export_document_to_plain_text(
        &ExportContext {
            package: &package,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&artifact.bytes).into_owned())
}

pub(super) fn project_folder_paths(
    docs: &[PathBuf],
    show_hidden: bool,
    collapsed: bool,
    filter: &ProjectionFilter<'_>,
    file_meta: &BTreeMap<PathBuf, ScannedLibraryDocumentMeta>,
    order: &mut Vec<PathBuf>,
) -> (usize, std::ops::Range<usize>, usize) {
    let start = order.len();
    let (hidden_count, matches) = if filter.hidden.is_empty()
        && filter.state.search_query.trim().is_empty()
        && filter.state.edition_filter.is_none()
    {
        if !collapsed {
            order.extend_from_slice(docs);
        }
        (0, docs.len())
    } else {
        let mut hidden_count = 0;
        let mut matches = 0;
        for path in docs {
            if !filter.hidden.is_empty() && filter.hidden.contains(&normalize_library_key(path)) {
                hidden_count += 1;
                if !show_hidden {
                    continue;
                }
            }
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            if matches_active_filter(path, name, filter) {
                matches += 1;
                if !collapsed {
                    order.push(path.clone());
                }
            }
        }
        (hidden_count, matches)
    };
    if !collapsed && order.len().saturating_sub(start) > 1 {
        let effective = filter
            .sort_field
            .effective_for_edition(filter.supports_status_tags);
        // Scanned folder lists are already sorted case-insensitively by filename ascending.
        if !(effective == DocumentLibrarySortField::Filename
            && filter.sort_direction == DocumentLibrarySortDirection::Ascending)
        {
            sort_library_paths(
                &mut order[start..],
                filter.sort_field,
                filter.sort_direction,
                filter.supports_status_tags,
                file_meta,
                &filter.state.edition_metadata,
            );
        }
    }
    (hidden_count, start..order.len(), matches)
}

fn valid_deadline(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes
            .iter()
            .enumerate()
            .all(|(i, b)| matches!(i, 4 | 7) || b.is_ascii_digit())
    {
        return false;
    }
    let year = value[..4].parse::<u32>().unwrap_or_default();
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match &value[5..7] {
        "02" if leap => 29,
        "02" => 28,
        "04" | "06" | "09" | "11" => 30,
        "01" | "03" | "05" | "07" | "08" | "10" | "12" => 31,
        _ => return false,
    };
    year > 0
        && value[8..]
            .parse::<u32>()
            .is_ok_and(|d| (1..=days).contains(&d))
}

pub(super) fn matches_active_filter(
    path: &Path,
    file_name: &str,
    filter: &ProjectionFilter<'_>,
) -> bool {
    if filter
        .state
        .edition_filter
        .as_ref()
        .is_some_and(|paths| !paths.contains(path))
    {
        return false;
    }
    if filter.state.search_query.trim().is_empty() {
        return true;
    }
    match filter.state.search_scope {
        DocumentLibrarySearchScope::Filenames => filter
            .filename_matcher
            .is_some_and(|matcher| matcher_matches_text(matcher, file_name)),
        DocumentLibrarySearchScope::Tags
        | DocumentLibrarySearchScope::Owner
        | DocumentLibrarySearchScope::Status
        | DocumentLibrarySearchScope::DueBy => {
            let Some(meta) = filter.state.edition_metadata.get(path) else {
                return false;
            };
            let query = filter.state.search_query.trim();
            let matches = |s: &str| {
                filter
                    .filename_matcher
                    .is_some_and(|m| matcher_matches_text(m, s))
            };
            match filter.state.search_scope {
                DocumentLibrarySearchScope::Tags => meta.tags.iter().any(|tag| matches(tag)),
                DocumentLibrarySearchScope::Owner => matches(&meta.owner),
                DocumentLibrarySearchScope::Status => meta
                    .status
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case(query)),
                DocumentLibrarySearchScope::DueBy => {
                    !meta.due.is_empty() && valid_deadline(query) && meta.due.as_str() <= query
                }
                _ => false,
            }
        }
        DocumentLibrarySearchScope::Contents => {
            filter.content_matches.is_some_and(|set| set.contains(path))
        }
    }
}

/// Projects the current filter and folder state into a compact ordered list.
#[must_use]
pub fn build_document_library_model(
    scanned: &[ScannedLibraryRoot],
    settings: &DocumentLibrarySettings,
    state: &DocumentLibraryState,
    content_matches: Option<&BTreeSet<PathBuf>>,
) -> DocumentLibraryModel {
    build_document_library_model_with_sort(scanned, settings, state, content_matches, false)
}

/// Projects the current filter, folder, and sort state into a compact ordered list.
#[must_use]
pub fn build_document_library_model_with_sort(
    scanned: &[ScannedLibraryRoot],
    settings: &DocumentLibrarySettings,
    state: &DocumentLibraryState,
    content_matches: Option<&BTreeSet<PathBuf>>,
    supports_status_tags: bool,
) -> DocumentLibraryModel {
    let has_query = !state.search_query.trim().is_empty();
    let filtered = has_query || state.edition_filter.is_some();
    let compiled_filename = if state.search_scope != DocumentLibrarySearchScope::Contents {
        compile_library_matcher(&state.search_query, state.use_regex)
            .ok()
            .flatten()
    } else {
        None
    };
    if has_query
        && state.search_scope != DocumentLibrarySearchScope::Contents
        && compiled_filename.is_none()
        && state.regex_error.is_some()
    {
        return DocumentLibraryModel::default();
    }

    let filter = ProjectionFilter {
        hidden: settings
            .hidden_documents
            .iter()
            .map(|p| normalize_library_key(p))
            .collect(),
        show_hidden: settings
            .show_hidden_folders
            .iter()
            .map(|p| normalize_library_key(p))
            .collect(),
        collapsed: settings
            .collapsed_folders
            .iter()
            .map(|p| normalize_library_key(p))
            .collect(),
        state,
        filename_matcher: compiled_filename.as_ref(),
        content_matches,
        sort_field: settings.sort_field,
        sort_direction: settings.sort_direction,
        supports_status_tags,
    };

    let mut sections = Vec::new();
    let mut visible_paths_order = Vec::new();
    for root in scanned {
        let root_key = normalize_library_key(&root.root_path);
        let root_show_hidden = filter.show_hidden.contains(&root_key);
        let root_collapsed = filter.collapsed.contains(&root_key);
        let (root_hidden_count, direct_items, direct_matches) = project_folder_paths(
            &root.direct_documents,
            root_show_hidden,
            root_collapsed,
            &filter,
            &root.document_meta,
            &mut visible_paths_order,
        );

        let (total_docs, subsections) = project_root_subsections(
            root,
            root_collapsed,
            filtered,
            &filter,
            &mut visible_paths_order,
        );

        if filtered && direct_matches == 0 && subsections.is_empty() {
            continue;
        }
        sections.push(DocumentLibrarySection {
            title: root.root_path.display().to_string(),
            root_path: root.root_path.clone(),
            unavailable: root.unavailable,
            show_hidden: root_show_hidden,
            collapsed: root_collapsed,
            hidden_count: root_hidden_count,
            direct_items,
            subsections,
            total_unfiltered_docs: total_docs,
        });
    }

    DocumentLibraryModel {
        sections,
        visible_paths_order,
        hidden_keys: filter.hidden,
    }
}

pub(super) fn project_root_subsections(
    root: &ScannedLibraryRoot,
    root_collapsed: bool,
    has_query: bool,
    filter: &ProjectionFilter<'_>,
    visible_paths_order: &mut Vec<PathBuf>,
) -> (usize, Vec<DocumentLibrarySubsection>) {
    if root_collapsed && !has_query {
        let total_docs = root.direct_documents.len()
            + root
                .subfolders
                .iter()
                .map(|sub| sub.documents.len())
                .sum::<usize>();
        return (total_docs, Vec::new());
    }
    let mut subsections = Vec::new();
    let mut total_docs = root.direct_documents.len();
    let mut collapsed_depth = None;

    for sub in &root.subfolders {
        total_docs += sub.documents.len();
        // Subtrees are contiguous in the depth-first scan.
        if collapsed_depth.is_some_and(|depth| sub.depth > depth) {
            continue;
        }
        collapsed_depth = None;
        let sub_key = normalize_library_key(&sub.folder_path);
        let sub_show_hidden = filter.show_hidden.contains(&sub_key);
        let sub_collapsed = filter.collapsed.contains(&sub_key);
        let (sub_hidden_count, sub_items, matches) = project_folder_paths(
            &sub.documents,
            sub_show_hidden,
            root_collapsed || sub_collapsed,
            filter,
            &root.document_meta,
            visible_paths_order,
        );
        if has_query && matches == 0 {
            continue;
        }
        if sub_collapsed {
            collapsed_depth = Some(sub.depth);
        }
        subsections.push(DocumentLibrarySubsection {
            folder_path: sub.folder_path.clone(),
            title: sub.folder_path.display().to_string(),
            depth: sub.depth,
            show_hidden: sub_show_hidden,
            collapsed: sub_collapsed,
            hidden_count: sub_hidden_count,
            items: sub_items,
            total_unfiltered_docs: sub.total_documents,
        });
    }

    (total_docs, subsections)
}

/// One content-search candidate per document, in first-seen scan order.
/// Overlapping roots retain independent listings, but share the same search hit.
#[must_use]
pub fn collect_all_scanned_paths(scanned: &[ScannedLibraryRoot]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut paths = Vec::new();
    for root in scanned {
        let documents = root
            .direct_documents
            .iter()
            .chain(root.subfolders.iter().flat_map(|sub| &sub.documents));
        for path in documents {
            // A single traversal never follows links or visits a directory twice.
            // Avoid building a second index for the common single-root case.
            #[cfg(windows)]
            let unique = scanned.len() == 1 || seen.insert(normalize_library_key(path));
            #[cfg(not(windows))]
            let unique = scanned.len() == 1 || seen.insert(path);
            if unique {
                paths.push(path.clone());
            }
        }
    }
    paths
}

#[cfg(test)]
mod sort_tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use rocx_app_core::edition::EditionLibraryDocumentMeta;
    use rocx_commands::PathSandbox;

    use super::{
        build_document_library_model, build_document_library_model_with_sort, scan_library_folders,
        sort_library_paths,
    };
    use crate::document_library::{
        DocumentLibraryState, ScannedLibraryDocumentMeta, ScannedLibraryRoot, ScannedSubfolder,
    };
    use crate::profile::{
        DocumentLibrarySettings, DocumentLibrarySortDirection, DocumentLibrarySortField,
    };

    fn names(paths: &[PathBuf]) -> Vec<&str> {
        paths
            .iter()
            .filter_map(|p| p.file_name().and_then(|s| s.to_str()))
            .collect()
    }

    #[test]
    fn sort_filename_asc_desc_case_insensitive_with_path_tiebreaker() {
        let mut paths = vec![
            PathBuf::from("z/Beta.docx"),
            PathBuf::from("a/alpha.docx"),
            PathBuf::from("b/Report.docx"),
            PathBuf::from("a/report.docx"),
        ];
        let file_meta = BTreeMap::new();
        let edition_meta = BTreeMap::new();

        sort_library_paths(
            &mut paths,
            DocumentLibrarySortField::Filename,
            DocumentLibrarySortDirection::Ascending,
            false,
            &file_meta,
            &edition_meta,
        );
        assert_eq!(
            paths,
            vec![
                PathBuf::from("a/alpha.docx"),
                PathBuf::from("z/Beta.docx"),
                PathBuf::from("a/report.docx"),
                PathBuf::from("b/Report.docx"),
            ]
        );

        sort_library_paths(
            &mut paths,
            DocumentLibrarySortField::Filename,
            DocumentLibrarySortDirection::Descending,
            false,
            &file_meta,
            &edition_meta,
        );
        assert_eq!(
            paths,
            vec![
                PathBuf::from("a/report.docx"),
                PathBuf::from("b/Report.docx"),
                PathBuf::from("z/Beta.docx"),
                PathBuf::from("a/alpha.docx"),
            ]
        );
    }

    #[test]
    fn sort_date_and_size_keep_missing_last_in_both_directions() {
        let a = PathBuf::from("a.docx");
        let b = PathBuf::from("b.docx");
        let c = PathBuf::from("c.docx");
        let d = PathBuf::from("d.docx");
        let mut file_meta = BTreeMap::new();
        file_meta.insert(
            a.clone(),
            ScannedLibraryDocumentMeta {
                modified_secs: Some(200),
                byte_len: Some(300),
            },
        );
        file_meta.insert(
            b.clone(),
            ScannedLibraryDocumentMeta {
                modified_secs: Some(100),
                byte_len: Some(100),
            },
        );
        file_meta.insert(
            c.clone(),
            ScannedLibraryDocumentMeta {
                modified_secs: Some(200),
                byte_len: Some(100),
            },
        );
        let edition_meta = BTreeMap::new();

        let mut date_paths = vec![d.clone(), c.clone(), a.clone(), b.clone()];
        sort_library_paths(
            &mut date_paths,
            DocumentLibrarySortField::Date,
            DocumentLibrarySortDirection::Ascending,
            false,
            &file_meta,
            &edition_meta,
        );
        assert_eq!(
            names(&date_paths),
            vec!["b.docx", "a.docx", "c.docx", "d.docx"]
        );

        sort_library_paths(
            &mut date_paths,
            DocumentLibrarySortField::Date,
            DocumentLibrarySortDirection::Descending,
            false,
            &file_meta,
            &edition_meta,
        );
        assert_eq!(
            names(&date_paths),
            vec!["a.docx", "c.docx", "b.docx", "d.docx"]
        );

        let mut size_paths = vec![d.clone(), a.clone(), c.clone(), b.clone()];
        sort_library_paths(
            &mut size_paths,
            DocumentLibrarySortField::Size,
            DocumentLibrarySortDirection::Ascending,
            false,
            &file_meta,
            &edition_meta,
        );
        assert_eq!(
            names(&size_paths),
            vec!["b.docx", "c.docx", "a.docx", "d.docx"]
        );

        sort_library_paths(
            &mut size_paths,
            DocumentLibrarySortField::Size,
            DocumentLibrarySortDirection::Descending,
            false,
            &file_meta,
            &edition_meta,
        );
        assert_eq!(
            names(&size_paths),
            vec!["a.docx", "b.docx", "c.docx", "d.docx"]
        );
    }

    #[test]
    fn sort_status_and_tags_normalize_keep_empty_last_and_fallback_when_unsupported() {
        let a = PathBuf::from("a.docx");
        let b = PathBuf::from("b.docx");
        let c = PathBuf::from("c.docx");
        let d = PathBuf::from("d.docx");
        let file_meta = BTreeMap::new();
        let mut edition_meta = BTreeMap::new();
        edition_meta.insert(
            a.clone(),
            EditionLibraryDocumentMeta {
                status: Some("  Review ".to_owned()),
                tags: vec![" Zeta ".to_owned(), "alpha".to_owned()],
                ..Default::default()
            },
        );
        edition_meta.insert(
            b.clone(),
            EditionLibraryDocumentMeta {
                status: Some("draft".to_owned()),
                tags: vec!["beta".to_owned()],
                ..Default::default()
            },
        );
        edition_meta.insert(
            c.clone(),
            EditionLibraryDocumentMeta {
                status: Some("   ".to_owned()),
                tags: vec!["  ".to_owned()],
                ..Default::default()
            },
        );
        edition_meta.insert(
            d.clone(),
            EditionLibraryDocumentMeta {
                status: Some("review".to_owned()),
                tags: vec!["alpha".to_owned(), "zeta".to_owned()],
                ..Default::default()
            },
        );

        let mut status_paths = vec![c.clone(), d.clone(), b.clone(), a.clone()];
        sort_library_paths(
            &mut status_paths,
            DocumentLibrarySortField::Status,
            DocumentLibrarySortDirection::Ascending,
            true,
            &file_meta,
            &edition_meta,
        );
        assert_eq!(
            names(&status_paths),
            vec!["b.docx", "a.docx", "d.docx", "c.docx"]
        );

        sort_library_paths(
            &mut status_paths,
            DocumentLibrarySortField::Status,
            DocumentLibrarySortDirection::Descending,
            true,
            &file_meta,
            &edition_meta,
        );
        assert_eq!(
            names(&status_paths),
            vec!["a.docx", "d.docx", "b.docx", "c.docx"]
        );

        let mut tag_paths = vec![c.clone(), b.clone(), d.clone(), a.clone()];
        sort_library_paths(
            &mut tag_paths,
            DocumentLibrarySortField::Tags,
            DocumentLibrarySortDirection::Ascending,
            true,
            &file_meta,
            &edition_meta,
        );
        assert_eq!(
            names(&tag_paths),
            vec!["a.docx", "d.docx", "b.docx", "c.docx"]
        );

        sort_library_paths(
            &mut tag_paths,
            DocumentLibrarySortField::Tags,
            DocumentLibrarySortDirection::Descending,
            true,
            &file_meta,
            &edition_meta,
        );
        assert_eq!(
            names(&tag_paths),
            vec!["b.docx", "a.docx", "d.docx", "c.docx"]
        );

        // Community fallback: Status and Tags fall back to Filename ordering.
        sort_library_paths(
            &mut status_paths,
            DocumentLibrarySortField::Status,
            DocumentLibrarySortDirection::Ascending,
            false,
            &file_meta,
            &edition_meta,
        );
        assert_eq!(
            names(&status_paths),
            vec!["a.docx", "b.docx", "c.docx", "d.docx"]
        );

        sort_library_paths(
            &mut tag_paths,
            DocumentLibrarySortField::Tags,
            DocumentLibrarySortDirection::Descending,
            false,
            &file_meta,
            &edition_meta,
        );
        assert_eq!(
            names(&tag_paths),
            vec!["d.docx", "c.docx", "b.docx", "a.docx"]
        );
    }

    #[test]
    fn build_model_sorts_direct_and_subfolder_documents_and_respects_edition_support() {
        let a = PathBuf::from("root/a.docx");
        let b = PathBuf::from("root/b.docx");
        let sa = PathBuf::from("root/sub/sa.docx");
        let sb = PathBuf::from("root/sub/sb.docx");
        let mut document_meta = BTreeMap::new();
        document_meta.insert(
            a.clone(),
            ScannedLibraryDocumentMeta {
                modified_secs: Some(10),
                byte_len: Some(10),
            },
        );
        document_meta.insert(
            b.clone(),
            ScannedLibraryDocumentMeta {
                modified_secs: Some(20),
                byte_len: Some(20),
            },
        );
        let root = ScannedLibraryRoot {
            root_path: PathBuf::from("root"),
            unavailable: false,
            direct_documents: vec![a.clone(), b.clone()],
            subfolders: vec![ScannedSubfolder {
                folder_path: PathBuf::from("root/sub"),
                relative_label: "sub".to_owned(),
                depth: 1,
                documents: vec![sa.clone(), sb.clone()],
                total_documents: 2,
            }],
            document_meta,
        };
        let mut state = DocumentLibraryState::default();
        state.edition_metadata.insert(
            sa.clone(),
            EditionLibraryDocumentMeta {
                status: Some("z-last".to_owned()),
                tags: Vec::new(),
                ..Default::default()
            },
        );
        state.edition_metadata.insert(
            sb.clone(),
            EditionLibraryDocumentMeta {
                status: Some("a-first".to_owned()),
                tags: Vec::new(),
                ..Default::default()
            },
        );

        let settings = DocumentLibrarySettings {
            sort_field: DocumentLibrarySortField::Status,
            sort_direction: DocumentLibrarySortDirection::Ascending,
            ..Default::default()
        };
        // Community fallback ignores Status and orders by Filename.
        let community = build_document_library_model(&[root.clone()], &settings, &state, None);
        assert_eq!(
            names(&community.visible_paths_order),
            vec!["a.docx", "b.docx", "sa.docx", "sb.docx"]
        );

        // Pro sorts by Status and keeps missing values last.
        let pro = build_document_library_model_with_sort(&[root], &settings, &state, None, true);
        assert_eq!(
            names(&pro.visible_paths_order),
            vec!["a.docx", "b.docx", "sb.docx", "sa.docx"]
        );
    }

    #[test]
    fn document_library_settings_serde_defaults_and_enum_helpers() {
        let parsed: DocumentLibrarySettings = serde_json::from_str("{}").expect("empty json");
        assert_eq!(parsed.sort_field, DocumentLibrarySortField::Filename);
        assert_eq!(
            parsed.sort_direction,
            DocumentLibrarySortDirection::Ascending
        );

        let json = serde_json::to_string(&DocumentLibrarySettings {
            sort_field: DocumentLibrarySortField::Tags,
            sort_direction: DocumentLibrarySortDirection::Descending,
            ..Default::default()
        })
        .expect("serialize");
        assert!(json.contains("\"sort_field\":\"tags\""));
        assert!(json.contains("\"sort_direction\":\"descending\""));
        let roundtrip: DocumentLibrarySettings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(roundtrip.sort_field, DocumentLibrarySortField::Tags);
        assert_eq!(
            roundtrip.sort_direction,
            DocumentLibrarySortDirection::Descending
        );

        assert_eq!(DocumentLibrarySortField::ALL_BASIC.len(), 3);
        assert_eq!(DocumentLibrarySortField::ALL_WITH_PRO.len(), 5);
        assert_eq!(
            DocumentLibrarySortDirection::Ascending.toggle(),
            DocumentLibrarySortDirection::Descending
        );
        assert_eq!(
            DocumentLibrarySortDirection::Descending.toggle(),
            DocumentLibrarySortDirection::Ascending
        );
        for field in DocumentLibrarySortField::ALL_WITH_PRO {
            assert!(field.label_key().starts_with("documentLibrary.sort."));
            assert!(!field.id_suffix().is_empty());
        }
    }

    #[test]
    fn scan_captures_modified_secs_and_byte_len_without_extra_calls() {
        let dir = std::env::temp_dir().join(format!(
            "rocx_scan_meta_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let file = dir.join("note.txt");
        std::fs::write(&file, b"hello world").expect("write");

        let roots = scan_library_folders(std::slice::from_ref(&dir), &PathSandbox::unrestricted());
        let meta = roots[0].document_meta.get(&file).expect("meta captured");
        assert_eq!(meta.byte_len, Some(11));
        assert!(meta.modified_secs.is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
