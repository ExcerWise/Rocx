use std::path::Path;
use std::time::Duration;

use super::super::args::TestMode;
use super::{RocxPassRequest, paper_from_unix_locale, parse_windows_imeasure, pdf_export_args};

fn dummy_req<'a>(ext: &'a str) -> RocxPassRequest<'a> {
    RocxPassRequest {
        rocx_cli: Path::new("rocx-cli"),
        input: Path::new("in.bin"),
        ext,
        mode: TestMode::Parity,
        work_dir: Path::new("work"),
        log_dir: Path::new("logs"),
        timeout: Duration::from_secs(30),
        default_paper: None,
    }
}

#[test]
fn pdf_export_args_omits_from_for_doc_and_keeps_for_docx_and_dotx() {
    let to_strings = |ext: &str| -> Vec<String> {
        pdf_export_args(&dummy_req(ext), Path::new("in.bin"), Path::new("out.pdf"))
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect()
    };

    let doc_args = to_strings("doc");
    assert!(!doc_args.iter().any(|a| a == "--from"));
    assert!(!doc_args.iter().any(|a| a == "--template-mode"));

    let docx_args = to_strings("docx");
    let idx = docx_args.iter().position(|a| a == "--from").unwrap();
    assert_eq!(docx_args[idx + 1], "docx");
    assert!(!docx_args.iter().any(|a| a == "--template-mode"));

    let dotx_args = to_strings("dotx");
    let f_idx = dotx_args.iter().position(|a| a == "--from").unwrap();
    assert_eq!(dotx_args[f_idx + 1], "dotx");
    let t_idx = dotx_args
        .iter()
        .position(|a| a == "--template-mode")
        .unwrap();
    assert_eq!(dotx_args[t_idx + 1], "edit");

    let mut word_req = dummy_req("docx");
    word_req.default_paper = Some("letter");
    let word_args: Vec<String> =
        pdf_export_args(&word_req, Path::new("in.bin"), Path::new("out.pdf"))
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
    let p_idx = word_args
        .iter()
        .position(|a| a == "--default-paper")
        .unwrap();
    assert_eq!(word_args[p_idx + 1], "letter");
}

#[test]
fn windows_imeasure_maps_metric_to_a4_and_imperial_to_letter() {
    let metric =
        "\r\nHKEY_CURRENT_USER\\Control Panel\\International\r\n    iMeasure    REG_SZ    0\r\n";
    let imperial =
        "\r\nHKEY_CURRENT_USER\\Control Panel\\International\r\n    iMeasure    REG_SZ    1\r\n";
    assert_eq!(parse_windows_imeasure(metric), Some("a4"));
    assert_eq!(parse_windows_imeasure(imperial), Some("letter"));
    assert_eq!(parse_windows_imeasure("unrelated output"), None);
}

#[test]
fn unix_locale_maps_us_ca_to_letter_and_others_to_a4() {
    assert_eq!(paper_from_unix_locale("en_US.UTF-8"), "letter");
    assert_eq!(paper_from_unix_locale("en_CA"), "letter");
    assert_eq!(paper_from_unix_locale("de_DE.UTF-8"), "a4");
    assert_eq!(paper_from_unix_locale(""), "a4");
}

#[test]
fn normalize_lexical_path_resolves_parent_and_current_segments() {
    use super::normalize_lexical_path;
    use std::path::PathBuf;

    let with_parent = PathBuf::from("a").join("b").join("..").join(".").join("c.docx");
    assert_eq!(
        normalize_lexical_path(&with_parent),
        PathBuf::from("a").join("c.docx")
    );

    let nested = PathBuf::from("root")
        .join("sub1")
        .join("sub2")
        .join("..")
        .join("..")
        .join("rocx-data")
        .join("doc.docx");
    assert_eq!(
        normalize_lexical_path(&nested),
        PathBuf::from("root").join("rocx-data").join("doc.docx")
    );
}
