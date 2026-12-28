use std::path::Path;
use std::process::Command;
use std::time::Duration;

use super::{
    EngineKind, format_word_request_json, format_word_request_json_with_recycle,
    is_poisoned_word_error, run_with_timeout,
};

#[test]
fn engine_kind_round_trips_cli_names() {
    assert_eq!(EngineKind::parse("word").unwrap(), EngineKind::Word);
    assert_eq!(EngineKind::parse("msword").unwrap(), EngineKind::Word);
    assert_eq!(EngineKind::parse("lo").unwrap(), EngineKind::LibreOffice);
    assert_eq!(
        EngineKind::parse("euro-office").unwrap(),
        EngineKind::EuroOffice
    );
    assert_eq!(EngineKind::Word.as_str(), "word");
    assert_eq!(EngineKind::LibreOffice.as_str(), "libreoffice");
    assert_eq!(EngineKind::EuroOffice.as_str(), "eurooffice");
    assert!(EngineKind::parse("unknown").is_err());
}

#[test]
fn run_with_timeout_drains_large_stdout_without_pipe_deadlock() {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("powershell");
        c.args([
            "-NoProfile",
            "-Command",
            "[Console]::Out.Write('x' * 131072)",
        ]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", "head -c 131072 /dev/zero | tr '\\0' 'x'"]);
        c
    };

    let out = run_with_timeout(&mut cmd, Duration::from_secs(10))
        .expect("large stdout should drain without timing out");
    assert_eq!(out.exit_code, 0);
    assert!(out.stdout.len() >= 131_072);
}

#[test]
fn detects_poisoned_word_com_errors_and_ignores_document_errors() {
    assert!(is_poisoned_word_error(
        "There is not enough memory or disk space to complete the operation."
    ));
    assert!(is_poisoned_word_error(
        "There is insufficient memory or disk space. Word cannot display the requested font."
    ));
    assert!(is_poisoned_word_error(
        "The global template, NORMAL.DOTM, is already open as an add-in program."
    ));
    assert!(is_poisoned_word_error(
        "You cannot close Microsoft Word because a dialog box is open.\nClick OK, switch to Word, and then close the dialog box."
    ));
    assert!(is_poisoned_word_error(
        "The remote procedure call failed. (0x800706BE)"
    ));
    assert!(is_poisoned_word_error(
        "The RPC server is unavailable. (0x800706BA)"
    ));
    assert!(is_poisoned_word_error("0x800A13E9"));
    assert!(is_poisoned_word_error("Command failed"));
    assert!(is_poisoned_word_error(
        "Word produced missing or empty PDF at C:\\tmp\\out.pdf"
    ));
    assert!(!is_poisoned_word_error("The file appears to be corrupted."));
    assert!(!is_poisoned_word_error(
        "You are attempting to open a file type that is blocked by your File Block settings in the Trust Center."
    ));
}

#[test]
fn format_word_request_json_with_recycle_serializes_allow_recycle_only_when_false() {
    let default_json = format_word_request_json(Path::new("C:\\in.docx"), Path::new("C:\\out.pdf"))
        .expect("default json");
    assert!(!default_json.contains("allow_recycle"));

    let no_recycle_json = format_word_request_json_with_recycle(
        Path::new("C:\\in.docx"),
        Path::new("C:\\out.pdf"),
        false,
    )
    .expect("no-recycle json");
    assert!(
        no_recycle_json.contains("\"allow_recycle\":false"),
        "expected allow_recycle=false in {no_recycle_json}"
    );
}
