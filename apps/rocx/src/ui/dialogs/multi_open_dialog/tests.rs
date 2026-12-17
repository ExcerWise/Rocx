use std::path::{Path, PathBuf};

use rocx_commands::{EditorSession, PathSandbox, SessionConfig};
use rocx_contracts::CommandId;
use rocx_i18n::Locale;
use rocx_store::{TemplateUpdateOutcome, list_master_subdocs};
use serde_json::json;

use super::{
    MultiOpenPromptDialogState, create_master_document_from_files, dedup_paths_preserving_order,
    format_created_master_banner, format_opened_editors_banner, open_files_in_new_editors,
};
use crate::native_io::NativeIoError;
use crate::profile::{ProfilePaths, ProfilePathsDesktopExt as _};
use crate::state::DocumentWindowState;

fn make_test_state(root: &Path, read_roots: Option<Vec<PathBuf>>) -> DocumentWindowState {
    let profile = ProfilePaths::from_root(root.join("profile"));
    let settings = profile.ensure_initialized().expect("init profile");
    let mut config = SessionConfig::default();
    if let Some(roots) = read_roots {
        config.sandbox = PathSandbox::confined(roots, Vec::new());
    }
    let session = EditorSession::new_blank(config).expect("blank session");
    DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    )
}

fn write_sample_docx(path: &Path, text: &str) -> Vec<u8> {
    let mut sess = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    sess.execute_command(rocx_commands::CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": text }),
    ))
    .unwrap();
    let bytes = sess.package().to_bytes().unwrap();
    std::fs::write(path, &bytes).unwrap();
    bytes
}

fn create_test_symlink(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link);
        false
    }
}

#[test]
fn dedup_paths_and_docx_filtering_preserve_order() {
    let p1 = PathBuf::from("ch1.docx");
    let p2 = PathBuf::from("notes.odt");
    let p3 = PathBuf::from("ch2.DOCX");
    let p4 = PathBuf::from("readme");
    let p5 = PathBuf::from("ch3.Docx");

    let st = MultiOpenPromptDialogState::from_paths(vec![
        p1.clone(),
        p2.clone(),
        p1.clone(),
        p3.clone(),
        p4.clone(),
        p2.clone(),
        p5.clone(),
    ]);

    assert_eq!(st.paths, vec![p1.clone(), p2, p3.clone(), p4, p5.clone()]);
    assert_eq!(st.selected_index, Some(0));
    assert_eq!(st.docx_paths(), vec![p1, p3, p5]);
    assert!(dedup_paths_preserving_order(Vec::new()).is_empty());
}

#[test]
fn can_create_master_respects_bounds() {
    let empty = MultiOpenPromptDialogState::from_paths(vec![PathBuf::from("a.odt")]);
    assert!(!empty.can_create_master());

    let one = MultiOpenPromptDialogState::from_paths(vec![PathBuf::from("a.docx")]);
    assert!(one.can_create_master());

    let at_max = MultiOpenPromptDialogState::from_paths(
        (0..rocx_store::MAX_MASTER_SUBDOCS)
            .map(|i| PathBuf::from(format!("c{i}.docx")))
            .collect(),
    );
    assert!(at_max.can_create_master());

    let over_max = MultiOpenPromptDialogState::from_paths(
        (0..=rocx_store::MAX_MASTER_SUBDOCS)
            .map(|i| PathBuf::from(format!("c{i}.docx")))
            .collect(),
    );
    assert!(!over_max.can_create_master());
}

#[test]
fn move_selected_up_and_down_updates_order_and_clears_error() {
    let a = PathBuf::from("a.docx");
    let b = PathBuf::from("b.docx");
    let c = PathBuf::from("c.docx");
    let mut st = MultiOpenPromptDialogState::from_paths(vec![a.clone(), b.clone(), c.clone()]);
    st.validation_error = Some("err".to_owned());

    // At index 0, moving up is a no-op and preserves error.
    st.move_selected_up();
    assert_eq!(st.selected_index, Some(0));
    assert_eq!(st.paths, vec![a.clone(), b.clone(), c.clone()]);

    // Move 0 -> 1 -> 2.
    st.move_selected_down();
    assert_eq!(st.selected_index, Some(1));
    assert_eq!(st.paths, vec![b.clone(), a.clone(), c.clone()]);
    assert!(st.validation_error.is_none());

    st.move_selected_down();
    assert_eq!(st.selected_index, Some(2));
    assert_eq!(st.paths, vec![b.clone(), c.clone(), a.clone()]);

    // At end, moving down is a no-op.
    st.move_selected_down();
    assert_eq!(st.selected_index, Some(2));
    assert_eq!(st.paths, vec![b.clone(), c.clone(), a.clone()]);

    // Move back up 2 -> 1.
    st.move_selected_up();
    assert_eq!(st.selected_index, Some(1));
    assert_eq!(st.paths, vec![b, a, c]);

    // None selection is a safe no-op.
    st.selected_index = None;
    st.move_selected_up();
    st.move_selected_down();
    assert_eq!(st.selected_index, None);
}

#[test]
fn create_master_document_links_docx_in_order_without_modifying_originals() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "rocx_multi_open_master_{}_{nanos}",
        std::process::id()
    ));
    let docs_dir = dir.join("docs");
    std::fs::create_dir_all(&docs_dir).unwrap();

    let ch1 = docs_dir.join("01_Intro.docx");
    let ch2 = docs_dir.join("02_Body.docx");
    let ch3 = docs_dir.join("03_Outro.docx");
    let skipped = docs_dir.join("notes.odt");
    let b1 = write_sample_docx(&ch1, "Chapter 1");
    let b2 = write_sample_docx(&ch2, "Chapter 2");
    let b3 = write_sample_docx(&ch3, "Chapter 3");
    std::fs::write(&skipped, b"dummy odt").unwrap();

    let mut state = make_test_state(&dir, Some(vec![docs_dir.clone()]));
    state
        .session
        .execute_command(rocx_commands::CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Previous active doc" }),
        ))
        .unwrap();

    let (inserted, master_state) = create_master_document_from_files(
        &mut state,
        &[ch1.clone(), skipped, ch2.clone(), ch3.clone()],
    )
    .expect("master created");

    assert_eq!(inserted, 3);
    assert_eq!(master_state.subdocs.len(), 3);
    let listed = list_master_subdocs(state.session.package());
    assert_eq!(listed.len(), 3);
    assert!(listed[0].target_path.ends_with("01_Intro.docx"));
    assert!(listed[1].target_path.ends_with("02_Body.docx"));
    assert!(listed[2].target_path.ends_with("03_Outro.docx"));
    assert!(state.session.lifecycle().source_path.is_none());

    // Originals on disk remain byte-for-byte identical.
    assert_eq!(std::fs::read(&ch1).unwrap(), b1);
    assert_eq!(std::fs::read(&ch2).unwrap(), b2);
    assert_eq!(std::fs::read(&ch3).unwrap(), b3);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn create_master_document_rejects_invalid_inputs_without_clobbering_active_doc() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "rocx_multi_open_reject_{}_{nanos}",
        std::process::id()
    ));
    let allowed_dir = dir.join("allowed");
    let outside_dir = dir.join("outside");
    std::fs::create_dir_all(&allowed_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let valid = allowed_dir.join("valid.docx");
    let outside = outside_dir.join("secret.docx");
    write_sample_docx(&valid, "Allowed");
    write_sample_docx(&outside, "Outside");

    let mut state = make_test_state(&dir, Some(vec![allowed_dir.clone()]));
    state
        .session
        .execute_command(rocx_commands::CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Keep me intact" }),
        ))
        .unwrap();
    let before_bytes = state.session.package().to_bytes().unwrap();
    assert!(state.is_dirty());

    // 1. Empty / non-.docx only.
    assert!(create_master_document_from_files(&mut state, &[]).is_err());
    assert!(
        create_master_document_from_files(&mut state, &[allowed_dir.join("notes.md")]).is_err()
    );
    assert_eq!(state.session.package().to_bytes().unwrap(), before_bytes);
    assert!(state.is_dirty());
    assert!(list_master_subdocs(state.session.package()).is_empty());

    // 2. > MAX_MASTER_SUBDOCS (65 .docx paths).
    let too_many: Vec<PathBuf> = (0..=rocx_store::MAX_MASTER_SUBDOCS)
        .map(|i| allowed_dir.join(format!("p{i}.docx")))
        .collect();
    assert!(create_master_document_from_files(&mut state, &too_many).is_err());
    assert_eq!(state.session.package().to_bytes().unwrap(), before_bytes);
    assert!(state.is_dirty());

    // 3. Outside-sandbox .docx path fails pre-validation without replacing active doc.
    assert!(create_master_document_from_files(&mut state, &[valid.clone(), outside]).is_err());
    assert_eq!(state.session.package().to_bytes().unwrap(), before_bytes);
    assert!(state.is_dirty());
    assert!(list_master_subdocs(state.session.package()).is_empty());

    // 4. Symlink .docx path rejected before replacing active doc (when OS allows creation).
    let link = allowed_dir.join("link.docx");
    if create_test_symlink(&valid, &link) {
        assert!(create_master_document_from_files(&mut state, &[valid, link]).is_err());
        assert_eq!(state.session.package().to_bytes().unwrap(), before_bytes);
        assert!(state.is_dirty());
        assert!(list_master_subdocs(state.session.package()).is_empty());
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn open_files_in_new_editors_inherits_sandbox_and_skips_bad_paths() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "rocx_multi_open_sdi_{}_{nanos}",
        std::process::id()
    ));
    let allowed_dir = dir.join("allowed");
    let outside_dir = dir.join("outside");
    std::fs::create_dir_all(&allowed_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let f1 = allowed_dir.join("one.docx");
    let f2 = allowed_dir.join("two.md");
    let f3 = allowed_dir.join("three.docx");
    let outside = outside_dir.join("blocked.docx");
    write_sample_docx(&f1, "One");
    std::fs::write(&f2, b"# Two").unwrap();
    write_sample_docx(&f3, "Three");
    write_sample_docx(&outside, "Blocked");

    let state = make_test_state(&dir, Some(vec![allowed_dir.clone()]));
    let link = allowed_dir.join("link.docx");
    let has_symlink = create_test_symlink(&f1, &link);

    let mut input = vec![f1.clone(), outside, f2.clone()];
    if has_symlink {
        input.push(link);
    }
    input.push(f3.clone());

    let mut spawned = Vec::new();
    let (opened, errors) = open_files_in_new_editors(&state, &input, |spec| {
        spawned.push(spec.clone());
        if spec
            .open_path
            .as_ref()
            .is_some_and(|p| p.ends_with("two.md"))
        {
            return Err(NativeIoError::SpawnFailed("mock failure".to_owned()));
        }
        Ok(spawned.len() as u32)
    });

    // f1 and f3 succeed; outside (+ optional symlink) rejected pre-spawn; f2 failed spawn.
    assert_eq!(opened, 2);
    assert_eq!(errors.len(), if has_symlink { 3 } else { 2 });
    assert_eq!(spawned.len(), 3);
    for spec in &spawned {
        assert!(spec.confined);
        assert_eq!(spec.profile_dir, state.profile.root());
        assert_eq!(spec.locale, Some(state.session.locale()));
        assert_eq!(spec.chrome_mode, Some(state.chrome.chrome_mode));
        assert_eq!(spec.read_roots, state.session.sandbox().read_roots());
        assert!(spec.open_path.is_some());
    }

    let created_banner = format_created_master_banner(Locale::En, 3);
    assert!(created_banner.contains('3'));
    assert!(!created_banner.starts_with("??"));

    let ok_banner = format_opened_editors_banner(Locale::En, 2, &[]);
    assert!(ok_banner.contains('2'));
    let partial_banner = format_opened_editors_banner(Locale::En, 2, &["bad".to_owned()]);
    assert!(partial_banner.contains('2') && partial_banner.contains("bad"));
    let all_err_banner = format_opened_editors_banner(Locale::En, 0, &["only err".to_owned()]);
    assert_eq!(all_err_banner, "only err");

    let all_err_banner = format_opened_editors_banner(Locale::En, 0, &["only err".to_owned()]);
    assert_eq!(all_err_banner, "only err");

    let mut copy_spawned = Vec::new();
    let (copy_opened, copy_errors) =
        super::open_files_as_copy_in_new_editors(&state, &input, |spec| {
            copy_spawned.push(spec.clone());
            Ok(copy_spawned.len() as u32)
        });
    assert_eq!(copy_opened, 3);
    assert_eq!(copy_errors.len(), if has_symlink { 2 } else { 1 });
    for spec in &copy_spawned {
        assert_eq!(spec.open_path, None);
        assert!(spec.open_as_copy.is_some());
    }

    let _ = std::fs::remove_dir_all(&dir);
}
