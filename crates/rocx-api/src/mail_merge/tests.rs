use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_commands::PathSandbox;
use rocx_store::{MailMergeDataType, MailMergeMainDocType, MailMergeSettings};

use crate::{
    ApiConfig, DocxClient, MailMergeDataSourceInput, MailMergeExecuteParams,
    MailMergeFieldInsertParams, MailMergeOutputMode,
};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);
impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let n = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("rocx_mm_api_{tag}_{}_{}", std::process::id(), n));
        std::fs::create_dir_all(&dir).unwrap();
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

#[test]
fn docx_client_mail_merge_end_to_end_and_record_cap() {
    let dir = TempDirGuard::new("main");
    let csv_path = dir.path().join("recipients.csv");
    std::fs::write(
        &csv_path,
        "FirstName,LastName\nAda,Lovelace\nGrace,Hopper\nAlan,Turing\n",
    )
    .unwrap();

    let cfg = ApiConfig {
        sandbox: PathSandbox::confined(
            vec![dir.path().to_path_buf()],
            vec![dir.path().to_path_buf()],
        ),
        ..ApiConfig::default()
    };
    let mut client = DocxClient::new_blank(cfg).unwrap();

    client
        .insert_mail_merge_field(&MailMergeFieldInsertParams {
            kind: "MERGEFIELD".to_owned(),
            field_name: Some("FirstName".to_owned()),
            before: Some("Hi ".to_owned()),
            ..Default::default()
        })
        .unwrap();

    let mm_settings = MailMergeSettings {
        main_document_type: MailMergeMainDocType::FormLetters,
        data_type: MailMergeDataType::TextFile,
        ..Default::default()
    };
    let st = client.set_mail_merge_settings(Some(&mm_settings)).unwrap();
    assert!(st.settings.is_some());

    let loaded = client
        .load_mail_merge_data_source(&MailMergeDataSourceInput::File {
            path: csv_path,
            format: None,
            delimiter: None,
        })
        .unwrap();
    assert_eq!(loaded.row_count, 3);
    assert_eq!(loaded.columns, vec!["FirstName", "LastName"]);

    let switched = client.set_mail_merge_preview_record(Some(1)).unwrap();
    assert_eq!(switched.preview_record_index, Some(1));

    let single_out = dir.path().join("merged.docx");
    let res = client
        .execute_mail_merge(&MailMergeExecuteParams {
            mode: MailMergeOutputMode::SingleDocx,
            output_path: single_out.clone(),
            limit: Some(2),
            prefix: None,
        })
        .unwrap();
    assert_eq!(res.total_records, 2);
    assert_eq!(res.merged_records, 2);
    assert!(single_out.exists());

    let sep_pdf_dir = dir.path().join("pdfs");
    std::fs::create_dir_all(&sep_pdf_dir).unwrap();
    let pdf_res = client
        .execute_mail_merge(&MailMergeExecuteParams {
            mode: MailMergeOutputMode::SeparatePdf,
            output_path: sep_pdf_dir.clone(),
            limit: Some(2),
            prefix: Some("letter".to_owned()),
        })
        .unwrap();
    assert_eq!(pdf_res.merged_records, 2);
    assert_eq!(pdf_res.output_paths.len(), 2);
    assert!(sep_pdf_dir.join("letter_0001.pdf").exists());
    assert!(sep_pdf_dir.join("letter_0002.pdf").exists());
}
