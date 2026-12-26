use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rocx_commands::{CommandRequest, EditorSession, PathSandbox, SessionConfig};
use rocx_contracts::CommandId;
use serde_json::json;

use super::{
    DocumentLibrarySearchScope, DocumentLibraryState, LibraryTextCache,
    MAX_DOCUMENT_LIBRARY_FOLDERS, MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS, add_library_folder,
    build_document_library_model, collect_all_scanned_paths, compile_library_matcher,
    context_menu_visibility_actions, extract_document_searchable_text, hide_documents,
    is_document_hidden, is_folder_showing_hidden, is_supported_library_document,
    matcher_matches_text, remove_library_folder, scan_library_folders, show_documents,
    toggle_folder_show_hidden,
};
use crate::profile::DocumentLibrarySettings;
use crate::ui::template_previews::TemplatePreviewKey;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("rocx_{prefix}_{}_{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_sample_docx(path: &PathBuf, text: &str) {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": text }),
        ))
        .expect("insert text");
    let bytes = session.package().to_bytes().expect("serialize docx");
    std::fs::write(path, bytes).expect("write docx");
}

#[test]
fn folder_management_hide_show_and_cleanup_work_within_caps() {
    let mut settings = DocumentLibrarySettings::default();
    let root_a = PathBuf::from("C:/Docs/Work");
    let root_b = PathBuf::from("C:/Docs/Personal");

    assert!(add_library_folder(&mut settings, root_a.clone()));
    assert!(!add_library_folder(
        &mut settings,
        PathBuf::from(if cfg!(windows) {
            r"c:\docs\work"
        } else {
            "C:/Docs/Work/"
        })
    ));
    assert!(add_library_folder(&mut settings, root_b.clone()));
    assert_eq!(settings.folders.len(), 2);

    let doc_a = root_a.join("sub").join("plan.docx");
    let doc_b = root_b.join("notes.md");
    assert_eq!(
        hide_documents(
            &mut settings,
            &[doc_a.clone(), doc_b.clone(), doc_a.clone()]
        ),
        2
    );
    assert!(is_document_hidden(&settings, &doc_a));
    assert!(is_document_hidden(&settings, &doc_b));
    assert_eq!(
        context_menu_visibility_actions(&settings, std::slice::from_ref(&doc_a)),
        (false, true)
    );
    assert_eq!(
        context_menu_visibility_actions(&settings, &[doc_a.clone(), root_a.join("open.docx")]),
        (true, true)
    );

    assert!(toggle_folder_show_hidden(
        &mut settings,
        &root_a.join("sub")
    ));
    assert!(is_folder_showing_hidden(&settings, &root_a.join("sub")));
    assert!(!is_folder_showing_hidden(&settings, &root_b));

    assert!(remove_library_folder(&mut settings, &root_a));
    assert!(!is_document_hidden(&settings, &doc_a));
    assert!(is_document_hidden(&settings, &doc_b));
    assert!(!is_folder_showing_hidden(&settings, &root_a.join("sub")));

    assert_eq!(
        show_documents(&mut settings, std::slice::from_ref(&doc_b)),
        1
    );
    assert!(!is_document_hidden(&settings, &doc_b));

    for i in 0..(MAX_DOCUMENT_LIBRARY_FOLDERS + 5) {
        add_library_folder(&mut settings, PathBuf::from(format!("C:\\Extra\\F{i}")));
    }
    assert_eq!(settings.folders.len(), MAX_DOCUMENT_LIBRARY_FOLDERS);

    let many_docs: Vec<PathBuf> = (0..(MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS + 5))
        .map(|i| PathBuf::from(format!("C:\\Docs\\Personal\\d{i}.docx")))
        .collect();
    hide_documents(&mut settings, &many_docs);
    assert_eq!(
        settings.hidden_documents.len(),
        MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS
    );
}

#[test]
fn missing_paths_require_a_reachable_ancestor_and_sandbox_access() {
    let tmp = TempDirGuard::new("library_missing");
    let allowed = tmp.0.join("allowed");
    std::fs::create_dir_all(&allowed).unwrap();
    let sandbox = PathSandbox::confined(vec![allowed.clone()], vec![]);
    assert!(!super::confirmed_missing(&allowed, &sandbox));
    assert!(super::confirmed_missing(
        &allowed.join("gone/file.docx"),
        &PathSandbox::unrestricted()
    ));
    assert!(!super::confirmed_missing(&tmp.0.join("outside"), &sandbox));
    assert!(!super::confirmed_missing(
        Path::new("relative.docx"),
        &sandbox
    ));
    let present = allowed.join("keep.txt");
    std::fs::write(&present, b"abc").unwrap();
    assert!(!super::confirmed_missing(&present, &sandbox));
    assert!(!super::confirmed_missing(
        &present.join("invalid"),
        &sandbox
    ));
}

#[test]
fn excluding_discovered_subtree_survives_reload_and_preserves_independent_roots() {
    let tmp = TempDirGuard::new("library_exclusion");
    let root = tmp.0.join("root");
    let sub = root.join("child");
    let child = sub.join("nested");
    std::fs::create_dir_all(&child).unwrap();
    let doc = child.join("keep.txt");
    std::fs::write(&doc, b"intact").unwrap();
    let mut settings = DocumentLibrarySettings::default();
    add_library_folder(&mut settings, root.clone());
    add_library_folder(&mut settings, child.clone());
    assert!(!super::remove_library_section(&mut settings, &root, &tmp.0));
    assert!(super::remove_library_section(&mut settings, &root, &sub));
    assert!(!super::remove_library_section(&mut settings, &root, &sub));
    let desktop = crate::profile::DesktopSettings {
        document_library: settings,
        ..Default::default()
    };
    let file = tmp.0.join("prefs.json");
    desktop.save(&file).unwrap();
    let mut settings = crate::profile::DesktopSettings::load(&file)
        .unwrap()
        .document_library;
    let scan = |s: &DocumentLibrarySettings| {
        super::scan_library_with_exclusions(
            &s.folders,
            &s.excluded_subfolders,
            &PathSandbox::unrestricted(),
            &Default::default(),
        )
    };
    let roots = scan(&settings);
    assert!(roots[0].subfolders.is_empty());
    assert_eq!(roots[1].direct_documents, vec![doc.clone()]);
    assert!(add_library_folder(&mut settings, sub.clone()));
    assert_eq!(settings.folders.len(), 2);
    let mut snapshot = scan(&settings);
    assert_eq!(snapshot[0].subfolders[0].total_documents, 1);
    snapshot[0].exclude_subtree(&child);
    assert!(snapshot[0].subfolders.is_empty());
    assert_eq!(snapshot[1].direct_documents, vec![doc.clone()]);
    assert!(super::remove_library_section(&mut settings, &root, &sub));
    assert!(remove_library_folder(&mut settings, &root));
    assert!(settings.excluded_subfolders.is_empty());
    assert_eq!(std::fs::read(&doc).unwrap(), b"intact");
}

#[test]
fn scan_keeps_later_siblings_and_roots_beyond_old_limits() {
    let tmp = TempDirGuard::new("library_large");
    let roots = [tmp.0.join("First"), tmp.0.join("Second")];
    let first = roots[0].join("A");
    let deep = (0..18).fold(roots[0].join("Z"), |p, _| p.join("d"));
    for dir in [&first, &deep, &roots[1]] {
        std::fs::create_dir_all(dir).unwrap();
    }
    for i in 0..2049 {
        std::fs::write(first.join(format!("{i}.txt")), b"").unwrap();
    }
    std::fs::write(deep.join("last.WP6"), b"").unwrap();
    std::fs::write(roots[1].join("other.DOCM"), b"").unwrap();
    let sandbox = PathSandbox::confined(roots.to_vec(), vec![]);
    let progress = super::LibraryScanProgress::default();
    let scanned = super::scan_library_with_progress(&roots, &sandbox, &progress);
    assert_eq!(scanned[0].subfolders[0].documents.len(), 2049);
    assert_eq!(scanned[0].subfolders[1].total_documents, 1);
    assert_eq!(scanned[0].subfolders.last().unwrap().folder_path, deep);
    assert_eq!(scanned[1].direct_documents.len(), 1);
    assert_eq!(progress.documents.load(super::Ordering::Relaxed), 2051);
    assert_eq!(progress.folders.load(super::Ordering::Relaxed), 22);
    progress.cancelled.store(true, super::Ordering::Relaxed);
    assert!(super::scan_library_with_progress(&roots, &sandbox, &progress).is_empty());
}

#[test]
#[ignore = "requires the external rocx-data corpus"]
fn scan_external_document_library() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../rocx-data");
    let start = std::time::Instant::now();
    let scanned = scan_library_folders(&[root], &PathSandbox::unrestricted());
    assert!(!scanned[0].unavailable);
    let elapsed = start.elapsed();
    let model =
        build_document_library_model(&scanned, &Default::default(), &Default::default(), None);
    let section = &model.sections[0];
    eprintln!(
        "{} paths, scan {elapsed:?}, projection {:?}",
        model.visible_paths_order.len(),
        start.elapsed() - elapsed
    );
    assert_eq!(
        section.total_unfiltered_docs,
        model.visible_paths_order.len()
    );
    for name in ["fidelity", "universities", "test-corpus", "korean"] {
        let sub = section
            .subsections
            .iter()
            .find(|s| s.folder_path.ends_with(name))
            .expect(name);
        eprintln!("{name} {}", sub.total_unfiltered_docs);
        assert!(sub.total_unfiltered_docs > 0);
    }
    assert!(model.visible_paths_order.len() > 2048);

    // Registering universities separately must not enqueue its subtree twice.
    let nested = section
        .subsections
        .iter()
        .find(|sub| sub.folder_path.ends_with("universities"))
        .unwrap();
    let mut overlapping = scan_library_folders(
        std::slice::from_ref(&nested.folder_path),
        &PathSandbox::unrestricted(),
    );
    let mut combined = scanned;
    combined.append(&mut overlapping);
    let queued = collect_all_scanned_paths(&combined);
    eprintln!(
        "Content search with overlapping roots: {} paths",
        queued.len()
    );
    assert_eq!(queued.len(), model.visible_paths_order.len());
    assert_eq!(queued, model.visible_paths_order);
}

#[test]
fn library_accepts_every_builtin_extension_case_insensitively() {
    for ext in rocx_io::registry::DOCUMENT_EXTENSIONS {
        let name = format!("Example.{}", ext.to_uppercase());
        assert!(is_supported_library_document(Path::new(&name)), "{ext}");
    }
    for name in ["file.docm", "file.dotm", "file.wp5", "file.wp6"] {
        assert!(is_supported_library_document(Path::new(name)));
    }
    for name in ["~$file.dotm", ".file.docm", "file", "file.docx.png"] {
        assert!(!is_supported_library_document(Path::new(name)));
    }
}

#[test]
fn recursive_scan_creates_subsections_filters_junk_and_respects_sandbox() {
    let tmp = TempDirGuard::new("doc_lib_scan");
    let root = tmp.0.join("Library");
    let sub_a = root.join("2026");
    let sub_empty = root.join("EmptyParent");
    let sub_deep = sub_empty.join("DeepDocs");
    let dot_dir = root.join(".git");
    let outside = tmp.0.join("Outside");
    std::fs::create_dir_all(&sub_a).unwrap();
    std::fs::create_dir_all(&sub_deep).unwrap();
    std::fs::create_dir_all(&dot_dir).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    let f_root = root.join("Alpha.docx");
    let f_lock = root.join("~$Alpha.docx");
    let f_img = root.join("cover.png");
    let f_sub = sub_a.join("Budget.odt");
    let f_deep = sub_deep.join("Spec.md");
    let f_dot = dot_dir.join("ignored.md");
    let f_out = outside.join("Secret.docx");
    std::fs::write(&f_root, b"docx").unwrap();
    std::fs::write(&f_lock, b"lock").unwrap();
    std::fs::write(&f_img, b"png").unwrap();
    std::fs::write(&f_sub, b"odt").unwrap();
    std::fs::write(&f_deep, b"# Spec").unwrap();
    std::fs::write(&f_dot, b"ignored").unwrap();
    std::fs::write(&f_out, b"secret").unwrap();

    assert!(is_supported_library_document(&f_root));
    assert!(!is_supported_library_document(&f_lock));
    assert!(!is_supported_library_document(&f_img));

    let sandbox = PathSandbox::confined(vec![root.clone()], vec![]);
    let scanned = scan_library_folders(&[root.clone(), outside.clone()], &sandbox);
    assert_eq!(scanned.len(), 2);

    assert!(!scanned[0].unavailable);
    assert_eq!(scanned[0].direct_documents, vec![f_root.clone()]);
    assert_eq!(scanned[0].subfolders.len(), 3);
    assert_eq!(scanned[0].subfolders[0].relative_label, "2026");
    assert_eq!(scanned[0].subfolders[0].documents, vec![f_sub.clone()]);
    assert_eq!(scanned[0].subfolders[1].relative_label, "EmptyParent");
    assert_eq!(scanned[0].subfolders[1].total_documents, 1);
    assert_eq!(
        scanned[0].subfolders[2].relative_label,
        "EmptyParent/DeepDocs"
    );
    assert_eq!(scanned[0].subfolders[2].documents, vec![f_deep.clone()]);

    // Outside-sandbox root is flagged unavailable rather than leaking contents.
    assert!(scanned[1].unavailable);
    assert!(scanned[1].direct_documents.is_empty());

    assert_eq!(
        collect_all_scanned_paths(&scanned),
        vec![f_root, f_sub, f_deep]
    );
}

#[test]
fn model_projection_handles_show_hidden_and_filename_or_content_regex_search() {
    let tmp = TempDirGuard::new("doc_lib_model");
    let root = tmp.0.join("Docs");
    let sub = root.join("Reports");
    std::fs::create_dir_all(&sub).unwrap();

    let f_visible = root.join("Quarterly.docx");
    let f_hidden = sub.join("DraftNotes.md");
    write_sample_docx(&f_visible, "Quarterly revenue forecast target");
    std::fs::write(&f_hidden, "# Secret\nHidden quarterly memo").unwrap();

    let sandbox = PathSandbox::confined(vec![root.clone()], vec![]);
    let scanned = scan_library_folders(std::slice::from_ref(&root), &sandbox);

    let mut settings = DocumentLibrarySettings::default();
    settings.folders.push(root.clone());
    hide_documents(&mut settings, std::slice::from_ref(&f_hidden));

    let mut state = DocumentLibraryState::default();

    // When Show Hidden is off on subfolder, hidden item is filtered out but subsection header remains.
    let model_hidden_off = build_document_library_model(&scanned, &settings, &state, None);
    assert_eq!(
        model_hidden_off.visible_paths_order,
        vec![f_visible.clone()]
    );
    assert_eq!(model_hidden_off.sections[0].subsections.len(), 1);
    assert!(model_hidden_off.sections[0].subsections[0].items.is_empty());
    assert_eq!(model_hidden_off.sections[0].subsections[0].hidden_count, 1);

    // Toggle Show Hidden on the subfolder.
    toggle_folder_show_hidden(&mut settings, &sub);
    let model_hidden_on = build_document_library_model(&scanned, &settings, &state, None);
    assert_eq!(
        model_hidden_on.visible_paths_order,
        vec![f_visible.clone(), f_hidden.clone()]
    );
    assert_eq!(model_hidden_on.sections[0].subsections[0].items, 1..2);

    // Filename regex search.
    state.search_query = "draft.*\\.md".to_owned();
    state.use_regex = true;
    state.search_scope = DocumentLibrarySearchScope::Filenames;
    let model_regex = build_document_library_model(&scanned, &settings, &state, None);
    assert_eq!(model_regex.visible_paths_order, vec![f_hidden.clone()]);

    // Invalid regex returns compile error.
    assert!(compile_library_matcher("[unclosed", true).is_err());

    // Content extraction + cache + content search filtering.
    let matcher = compile_library_matcher("forecast", false)
        .unwrap()
        .expect("matcher");
    let (k_vis, t_vis) = extract_document_searchable_text(&f_visible, &sandbox).unwrap();
    let (k_hid, t_hid) = extract_document_searchable_text(&f_hidden, &sandbox).unwrap();
    assert!(matcher_matches_text(&matcher, &t_vis));
    assert!(!matcher_matches_text(&matcher, &t_hid));

    let mut text_cache = LibraryTextCache::default();
    text_cache.insert(k_vis.clone(), t_vis);
    text_cache.insert(k_hid.clone(), t_hid);
    assert!(text_cache.get_and_touch(&k_vis).is_some());
    let stale_key =
        TemplatePreviewKey::new(f_visible.clone(), k_vis.mtime_secs + 1, k_vis.byte_len);
    assert!(text_cache.get_and_touch(&stale_key).is_none());

    state.search_query = "forecast".to_owned();
    state.use_regex = false;
    state.search_scope = DocumentLibrarySearchScope::Contents;
    let mut hits = BTreeSet::new();
    hits.insert(f_visible.clone());
    let model_content = build_document_library_model(&scanned, &settings, &state, Some(&hits));
    assert_eq!(model_content.visible_paths_order, vec![f_visible]);
    state.edition_filter = Some(BTreeSet::from([f_hidden.clone()]));
    let intersection = build_document_library_model(&scanned, &settings, &state, Some(&hits));
    assert!(intersection.sections.is_empty());
    state.search_query.clear();
    let filtered = build_document_library_model(&scanned, &settings, &state, None);
    assert_eq!(filtered.visible_paths_order, vec![f_hidden]);
    state.edition_filter = Some(BTreeSet::new());
    assert!(
        build_document_library_model(&scanned, &settings, &state, None)
            .sections
            .is_empty()
    );
}

#[test]
fn pruning_a_large_selection_keeps_order_and_reanchors_after_collapse() {
    let paths: Vec<_> = (0..4096)
        .map(|i| PathBuf::from(format!("doc-{i}")))
        .collect();
    let mut state = DocumentLibraryState::default();
    state.select_all_visible(&paths);
    state.prune_selection_to_visible(&paths[2048..]);
    assert_eq!(state.selected_paths, paths[2048..]);
    assert_eq!(state.anchor_path.as_ref(), Some(&paths[2048]));
    state.prune_selection_to_visible(&[]);
    assert!(state.selected_paths.is_empty());
    assert!(state.anchor_path.is_none());
}

#[test]
fn selection_state_machine_supports_single_ctrl_shift_right_click_and_prune() {
    let p1 = PathBuf::from("C:\\Docs\\a.docx");
    let p2 = PathBuf::from("C:\\Docs\\b.docx");
    let p3 = PathBuf::from("C:\\Docs\\c.docx");
    let order = vec![p1.clone(), p2.clone(), p3.clone()];

    let mut state = DocumentLibraryState::default();
    state.select_single(p1.clone());
    assert_eq!(state.selected_paths, vec![p1.clone()]);

    state.select_range(&order, &p3);
    assert_eq!(state.selected_paths, order);

    // Right-clicking an already selected item preserves multi-selection.
    state.prepare_context_menu_selection(&p2);
    assert_eq!(state.selected_paths, order);

    // Ctrl+Click toggles item off.
    state.toggle_select(p2.clone());
    assert_eq!(state.selected_paths, vec![p1.clone(), p3.clone()]);

    // Right-clicking an unselected item collapses selection to that item.
    state.prepare_context_menu_selection(&p2);
    assert_eq!(state.selected_paths, vec![p2.clone()]);

    state.select_all_visible(&order);
    assert_eq!(state.selected_paths.len(), 3);

    state.prune_selection_to_visible(&[p1.clone(), p3.clone()]);
    assert_eq!(state.selected_paths, vec![p1, p3]);
}

#[test]
fn extract_searchable_text_covers_txt_html_odt_and_path_normalization_edges() {
    use rocx_io::{ExportContext, ExportOptions, FormatId, FormatRegistry};

    assert!(super::library_path_eq(
        Path::new("Docs/Work/"),
        Path::new("Docs/Work")
    ));
    assert!(super::is_path_under_root(
        Path::new("Docs/Work/Sub/a.docx"),
        Path::new("Docs/Work/")
    ));
    assert!(!super::is_path_under_root(
        Path::new("Docs/Work2/a.docx"),
        Path::new("Docs/Work")
    ));

    let tmp = TempDirGuard::new("doc_lib_formats");
    let root = tmp.0.join("Root");
    std::fs::create_dir_all(&root).unwrap();
    let sandbox = PathSandbox::confined(vec![root.clone()], vec![]);

    let txt_path = root.join("readme.txt");
    std::fs::write(&txt_path, "\u{FEFF}Plain text searchable needle").unwrap();
    let (_, txt_body) = extract_document_searchable_text(&txt_path, &sandbox).unwrap();
    assert_eq!(txt_body, "Plain text searchable needle");

    let html_path = root.join("notes.html");
    std::fs::write(&html_path, "<html><body><p>Html clause</p></body></html>").unwrap();
    let (_, html_body) = extract_document_searchable_text(&html_path, &sandbox).unwrap();
    assert!(html_body.contains("Html clause"));

    let docx_tmp = root.join("src.docx");
    write_sample_docx(&docx_tmp, "OpenDocument searchable phrase");
    let (pkg, _) = rocx_store::OoxmlPackage::from_bytes(
        &std::fs::read(&docx_tmp).unwrap(),
        &rocx_contracts::ResourceLimits::DEFAULT,
    )
    .unwrap();
    let odt_bytes = FormatRegistry::with_builtin_codecs()
        .export_bytes(
            &FormatId::Odt,
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .unwrap()
        .bytes;
    let odt_path = root.join("converted.odt");
    std::fs::write(&odt_path, odt_bytes).unwrap();
    let (_, odt_body) = extract_document_searchable_text(&odt_path, &sandbox).unwrap();
    assert!(odt_body.contains("OpenDocument searchable phrase"));
}

#[test]
fn library_search_waits_for_the_latest_edit_in_both_scopes() {
    for scope in [
        DocumentLibrarySearchScope::Filenames,
        DocumentLibrarySearchScope::Contents,
    ] {
        let mut state = DocumentLibraryState {
            search_scope: scope,
            search_query: "old".into(),
            use_regex: true,
            regex_error: Some("old error".into()),
            ..Default::default()
        };
        if scope == DocumentLibrarySearchScope::Contents {
            state.begin_content_search(20);
            state.update_content_search_progress(4, 20);
        }
        for edit in ["[", "[ab", "[abc]"] {
            assert_eq!(
                state.stage_search_query(edit.into()),
                Some(std::time::Duration::from_millis(500))
            );
            assert_eq!(state.search_input_text(), edit);
            assert_eq!(state.search_query, "old");
            assert!(state.regex_error.is_none());
            assert!(!state.searching_contents);
            assert_eq!(state.search_progress_total, 0);
        }
        assert!(state.apply_pending_search_query());
        assert_eq!(state.search_query, "[abc]");
        assert!(!state.apply_pending_search_query());
    }
}

#[test]
fn clearing_the_search_cancels_pending_edits_immediately() {
    for empty in ["", "  "] {
        let mut state = DocumentLibraryState {
            search_query: "old".into(),
            ..Default::default()
        };
        assert!(state.stage_search_query("new".into()).is_some());
        assert_eq!(state.stage_search_query(empty.into()), None);
        assert!(state.search_input_text().is_empty());
        assert!(!state.apply_pending_search_query());
        assert!(state.search_query.is_empty());
    }
}

#[test]
fn content_search_progress_begin_and_update() {
    let mut state = DocumentLibraryState::default();
    assert!(!state.searching_contents);
    assert_eq!(state.search_progress_scanned, 0);
    assert_eq!(state.search_progress_total, 0);
    assert_eq!(state.content_search_progress_percent(), 0.0);
    assert!(!state.is_content_search_indeterminate());

    state.begin_content_search(0);
    assert!(state.searching_contents);
    assert!(state.is_content_search_indeterminate());
    assert_eq!(state.content_search_progress_percent(), 0.0);

    state.begin_content_search(10);
    assert!(state.searching_contents);
    assert_eq!(state.search_progress_scanned, 0);
    assert_eq!(state.search_progress_total, 10);
    assert!(state.is_content_search_indeterminate());

    state.update_content_search_progress(3, 10);
    assert_eq!(state.search_progress_scanned, 3);
    assert!(!state.is_content_search_indeterminate());
    assert!((state.content_search_progress_percent() - 30.0).abs() < 0.01);
}

#[test]
fn content_search_progress_clamping_and_reset() {
    let mut state = DocumentLibraryState::default();
    state.begin_content_search(10);

    // Exceeding total is clamped cleanly to 100%.
    state.update_content_search_progress(15, 10);
    assert_eq!(state.search_progress_scanned, 10);
    assert_eq!(state.search_progress_total, 10);
    assert!((state.content_search_progress_percent() - 100.0).abs() < 0.01);

    state.reset_content_search_progress();
    assert!(!state.searching_contents);
    assert_eq!(state.search_progress_scanned, 0);
    assert_eq!(state.search_progress_total, 0);
    assert_eq!(state.content_search_progress_percent(), 0.0);
    assert!(!state.is_content_search_indeterminate());
}

#[test]
fn content_search_counts_each_path_once_across_overlapping_roots() {
    let tmp = TempDirGuard::new("library_overlap");
    let parent = tmp.0.join("Docs");
    let child = parent.join("Reports");
    let nested = child.join("2026");
    std::fs::create_dir_all(&nested).unwrap();
    let a = parent.join("notes.txt");
    let b = child.join("notes.txt");
    let c = nested.join("report.txt");
    for file in [&a, &b, &c] {
        std::fs::write(file, "forecast").unwrap();
    }
    let sandbox = PathSandbox::unrestricted();
    let matcher = compile_library_matcher("forecast", false).unwrap().unwrap();
    let cache = std::sync::Mutex::new(LibraryTextCache::default());

    for (roots, expected) in [
        ([&parent, &child], [&a, &b, &c]),
        ([&child, &parent], [&b, &c, &a]),
    ] {
        let scanned = scan_library_folders(&roots.map(PathBuf::clone), &sandbox);
        let paths = collect_all_scanned_paths(&scanned);
        assert_eq!(paths, expected.map(PathBuf::clone));
        let (cursor, hits) = super::search_library_content_batch(
            &paths,
            0,
            &matcher,
            &sandbox,
            &cache,
            std::time::Duration::MAX,
        );
        assert_eq!(cursor, 3);
        assert_eq!(hits, paths);

        let mut state = DocumentLibraryState {
            search_query: "forecast".to_owned(),
            search_scope: DocumentLibrarySearchScope::Contents,
            ..Default::default()
        };
        state.begin_content_search(paths.len());
        state.update_content_search_progress(cursor, paths.len());
        assert_eq!(state.search_progress_total, 3);
        assert_eq!(state.content_search_progress_percent(), 100.0);
        let matches = hits.into_iter().collect();
        let model =
            build_document_library_model(&scanned, &Default::default(), &state, Some(&matches));
        assert_eq!(model.sections.len(), 2);
        assert_eq!(model.visible_paths_order.len(), 5);
    }

    // An independently configured child remains searchable after a parent exclusion.
    let scanned = super::scan_library_with_exclusions(
        &[parent.clone(), child],
        &[(parent, PathBuf::from("Reports"))],
        &sandbox,
        &Default::default(),
    );
    assert_eq!(collect_all_scanned_paths(&scanned), vec![a, b, c]);
}

#[test]
fn search_library_content_batch_advances_incrementally_and_uses_cache() {
    let tmp = TempDirGuard::new("doc_lib_batch_search");
    let root = tmp.0.join("Root");
    std::fs::create_dir_all(&root).unwrap();
    let sandbox = PathSandbox::confined(vec![root.clone()], vec![]);

    let f1 = root.join("alpha.txt");
    let f2 = root.join("beta.txt");
    let f3 = root.join("gamma.txt");
    let f_missing = root.join("missing.txt");
    std::fs::write(&f1, "Quarterly budget forecast").unwrap();
    std::fs::write(&f2, "Unrelated meeting minutes").unwrap();
    std::fs::write(&f3, "Revised forecast summary").unwrap();

    let paths = vec![f1.clone(), f2.clone(), f3.clone(), f_missing];
    let matcher = compile_library_matcher("forecast", false)
        .unwrap()
        .expect("matcher");
    let cache = std::sync::Mutex::new(LibraryTextCache::default());

    // Zero duration forces one file per batch so progress advances step by step.
    let mut cursor = 0usize;
    let mut all_matches = Vec::new();
    let mut observed_cursors = Vec::new();
    while cursor < paths.len() {
        let (next, batch) = super::search_library_content_batch(
            &paths,
            cursor,
            &matcher,
            &sandbox,
            &cache,
            std::time::Duration::ZERO,
        );
        observed_cursors.push(next);
        all_matches.extend(batch);
        cursor = next;
    }
    assert_eq!(observed_cursors, vec![1, 2, 3, 4]);
    assert_eq!(all_matches, vec![f1.clone(), f3.clone()]);

    // Out-of-bounds start_idx completes immediately with no matches.
    assert_eq!(
        super::search_library_content_batch(
            &paths,
            paths.len(),
            &matcher,
            &sandbox,
            &cache,
            std::time::Duration::from_secs(1),
        ),
        (paths.len(), Vec::new())
    );

    // Removing a file proves the second pass still finds hits via LibraryTextCache.
    let k1 = super::probe_template_preview_key(&f1, &sandbox).unwrap();
    assert!(cache.lock().unwrap().get_and_touch(&k1).is_some());
    let (_next, cached_hits) = super::search_library_content_batch(
        &paths[..2],
        0,
        &matcher,
        &sandbox,
        &cache,
        std::time::Duration::from_secs(1),
    );
    assert_eq!(cached_hits, vec![f1]);
}

#[test]
fn folder_collapse_toggle_ancestor_hiding_visible_order_and_cleanup() {
    let tmp = TempDirGuard::new("doc_lib_collapse");
    let root = tmp.0.join("Root");
    let sub_a = root.join("A");
    let sub_b = sub_a.join("B");
    std::fs::create_dir_all(&sub_b).unwrap();

    let doc_root = root.join("root.txt");
    let doc_a = sub_a.join("a.txt");
    let doc_b = sub_b.join("b.txt");
    std::fs::write(&doc_root, "root doc").unwrap();
    std::fs::write(&doc_a, "folder a doc").unwrap();
    std::fs::write(&doc_b, "deep target").unwrap();

    let sandbox = PathSandbox::confined(vec![root.clone()], vec![]);
    let scanned = scan_library_folders(std::slice::from_ref(&root), &sandbox);
    let mut settings = DocumentLibrarySettings::default();
    let mut state = DocumentLibraryState::default();

    // Default expanded state includes all docs and both subsections.
    let m_open = build_document_library_model(&scanned, &settings, &state, None);
    assert!(!m_open.sections[0].collapsed);
    assert_eq!(m_open.sections[0].subsections.len(), 2);
    assert_eq!(
        m_open.visible_paths_order,
        vec![doc_root.clone(), doc_a.clone(), doc_b.clone()]
    );

    // Collapsing A hides nested B and keeps only Root's direct doc in visible order.
    assert!(super::toggle_folder_collapsed(&mut settings, &sub_a));
    let m_a_col = build_document_library_model(&scanned, &settings, &state, None);
    assert_eq!(m_a_col.sections[0].subsections.len(), 1);
    assert_eq!(m_a_col.sections[0].subsections[0].folder_path, sub_a);
    assert!(m_a_col.sections[0].subsections[0].collapsed);
    assert_eq!(m_a_col.visible_paths_order, vec![doc_root.clone()]);

    // Collapsing Root hides all direct + nested docs from visible selection order.
    assert!(super::toggle_folder_collapsed(&mut settings, &root));
    let m_r_col = build_document_library_model(&scanned, &settings, &state, None);
    assert!(m_r_col.sections[0].collapsed);
    assert!(m_r_col.visible_paths_order.is_empty());

    // Uncollapsing Root with A still collapsed: filename query matching only B keeps B reachable.
    assert!(!super::toggle_folder_collapsed(&mut settings, &root));
    state.search_query = "b.txt".to_owned();
    let m_query = build_document_library_model(&scanned, &settings, &state, None);
    assert_eq!(m_query.sections[0].subsections.len(), 1);
    assert_eq!(m_query.sections[0].subsections[0].folder_path, sub_b);
    assert_eq!(m_query.visible_paths_order, vec![doc_b]);

    // Removing Root cleans up collapsed_folders entries under Root.
    settings.folders.push(root.clone());
    assert!(remove_library_folder(&mut settings, &root));
    assert!(settings.collapsed_folders.is_empty());
}

#[test]
fn toggle_bounded_folder_flag_handles_zero_cap_without_panicking() {
    let mut list = Vec::new();
    let folder = PathBuf::from("/tmp/sample");
    assert!(!super::scan_library_exclusions::toggle_bounded_folder_flag(
        &mut list, &folder, 0
    ));
    assert!(list.is_empty());

    assert!(super::scan_library_exclusions::toggle_bounded_folder_flag(
        &mut list, &folder, 1
    ));
    assert_eq!(list, vec![folder.clone()]);

    let other = PathBuf::from("/tmp/other");
    assert!(super::scan_library_exclusions::toggle_bounded_folder_flag(
        &mut list, &other, 1
    ));
    assert_eq!(list, vec![other]);
}

#[test]
fn reconcile_library_roots_quick_rescans_only_changed_roots() {
    let tmp = TempDirGuard::new("doc_lib_quick_reconcile");
    let root_a = tmp.0.join("RootA");
    let root_b = tmp.0.join("RootB");
    std::fs::create_dir_all(&root_a).unwrap();
    std::fs::create_dir_all(&root_b).unwrap();
    let doc_a = root_a.join("a.txt");
    let doc_b = root_b.join("b.txt");
    std::fs::write(&doc_a, "alpha").unwrap();
    std::fs::write(&doc_b, "beta").unwrap();

    let sandbox = PathSandbox::confined(vec![tmp.0.clone()], vec![]);
    let roots = vec![root_a.clone(), root_b.clone()];
    let initial = scan_library_folders(&roots, &sandbox);
    let progress = super::LibraryScanProgress::default();

    // Unchanged roots keep snapshots without marking changed.
    let (same, changed) =
        super::reconcile_library_roots_quick(&initial, &roots, &[], &sandbox, &progress);
    assert!(!changed);
    assert_eq!(same.len(), 2);
    assert_eq!(same[0].direct_documents, vec![doc_a.clone()]);
    assert_eq!(same[1].direct_documents, vec![doc_b.clone()]);

    // Adding a file to RootB rescans only RootB.
    let doc_b2 = root_b.join("b2.txt");
    std::fs::write(&doc_b2, "beta two").unwrap();
    let (updated, changed) =
        super::reconcile_library_roots_quick(&same, &roots, &[], &sandbox, &progress);
    assert!(changed);
    assert_eq!(updated[0].direct_documents, vec![doc_a]);
    assert_eq!(updated[1].direct_documents, vec![doc_b, doc_b2]);
}

#[test]
fn collapsed_root_skips_subsections_and_hidden_keys_match_settings() {
    let tmp = TempDirGuard::new("doc_lib_hidden_keys");
    let root = tmp.0.join("Root");
    let sub = root.join("Sub");
    std::fs::create_dir_all(&sub).unwrap();
    let doc_root = root.join("visible.txt");
    let doc_sub = sub.join("hidden.txt");
    std::fs::write(&doc_root, "v").unwrap();
    std::fs::write(&doc_sub, "h").unwrap();

    let sandbox = PathSandbox::confined(vec![root.clone()], vec![]);
    let scanned = scan_library_folders(std::slice::from_ref(&root), &sandbox);
    let mut settings = DocumentLibrarySettings::default();
    super::hide_documents(&mut settings, std::slice::from_ref(&doc_sub));
    let state = DocumentLibraryState::default();

    // Unfiltered with hidden off: hidden key populated, hidden doc excluded from visible order.
    let model = build_document_library_model(&scanned, &settings, &state, None);
    assert!(
        model
            .hidden_keys
            .contains(&super::normalize_library_key(&doc_sub))
    );
    assert_eq!(model.visible_paths_order, vec![doc_root.clone()]);

    // Show hidden on subfolder includes the hidden doc.
    assert!(super::toggle_folder_show_hidden(&mut settings, &sub));
    let model_shown = build_document_library_model(&scanned, &settings, &state, None);
    assert_eq!(
        model_shown.visible_paths_order,
        vec![doc_root, doc_sub.clone()]
    );

    // Collapsing root skips subsection projection when unfiltered.
    assert!(super::toggle_folder_collapsed(&mut settings, &root));
    let model_col = build_document_library_model(&scanned, &settings, &state, None);
    assert!(model_col.sections[0].collapsed);
    assert!(model_col.sections[0].subsections.is_empty());
    assert!(model_col.visible_paths_order.is_empty());
}
