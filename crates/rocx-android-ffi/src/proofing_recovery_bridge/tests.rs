use std::time::{SystemTime, UNIX_EPOCH};

use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_recovery::RecoveryStore;
use serde_json::json;

use super::{
    available_font_families, discard_recoverable_draft, list_recoverable_drafts,
    proofing_pack_catalog, restore_recoverable_draft,
};
use crate::error::AndroidFfiError;

fn unique_temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    std::env::temp_dir().join(format!(
        "rocx-android-recovery-{label}-{}-{nanos}",
        std::process::id()
    ))
}

#[test]
fn catalog_and_font_families_expose_expected_entries() {
    let packs = proofing_pack_catalog();
    assert!(!packs.is_empty());
    let de = packs
        .iter()
        .find(|p| p.id == "dict-de-DE")
        .expect("German dictionary pack");
    assert_eq!(de.language_tag, "de-DE");
    assert_eq!(de.files.len(), 2);
    assert!(de.files.iter().all(|f| f.url.starts_with("https://")));
    assert!(de.files.iter().all(|f| f.sha256_hex.len() == 64));
    assert!(de.files.iter().all(|f| f.max_bytes > 0));

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let families = available_font_families(&fonts);
    assert!(families.contains(&"Calibri".to_owned()));
    assert!(families.contains(&"Carlito".to_owned()));
    assert_eq!(families.len(), 14);
}

#[test]
fn recovery_list_restore_and_discard_lifecycle_works() {
    let dir = unique_temp_dir("lifecycle");
    let dir_str = dir.to_string_lossy().into_owned();

    assert!(
        list_recoverable_drafts(&dir_str)
            .expect("empty dir")
            .is_empty()
    );

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").expect("cmd"),
            json!({ "text": "Recovered draft body" }),
        ))
        .expect("insert");

    let store = RecoveryStore::with_defaults(&dir).expect("store");
    let doc_id = session.document_id().clone();
    let rev = session.snapshot().revision;
    store
        .write_snapshot(&doc_id, rev, session.package(), Some("Notes.docx"))
        .expect("write snapshot");

    let drafts = list_recoverable_drafts(&dir_str).expect("list drafts");
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].document_id, doc_id.as_str());
    assert_eq!(drafts[0].display_name.as_deref(), Some("Notes.docx"));
    assert_eq!(drafts[0].generation, 1);

    let restored = restore_recoverable_draft(&dir_str, doc_id.as_str()).expect("restore");
    assert_eq!(restored.meta.source_name.as_deref(), Some("Notes.docx"));

    discard_recoverable_draft(&dir_str, doc_id.as_str()).expect("discard");
    assert!(
        list_recoverable_drafts(&dir_str)
            .expect("after discard")
            .is_empty()
    );

    // Validation errors.
    assert!(matches!(
        list_recoverable_drafts("   "),
        Err(AndroidFfiError::InvalidInput { .. })
    ));
    assert!(matches!(
        restore_recoverable_draft(&dir_str, "../bad"),
        Err(AndroidFfiError::InvalidInput { .. })
    ));
    assert!(matches!(
        discard_recoverable_draft(&dir_str, ""),
        Err(AndroidFfiError::InvalidInput { .. })
    ));

    let _ = std::fs::remove_dir_all(&dir);
}
