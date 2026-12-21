use super::*;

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
    assert!(!is_poisoned_word_error(
        "The file appears to be corrupted."
    ));
    assert!(!is_poisoned_word_error(
        "You are attempting to open a file type that is blocked by your File Block settings in the Trust Center."
    ));
}
