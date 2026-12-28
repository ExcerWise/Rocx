use std::fs;

use super::{load_resumed_cases, run_pdf_fidelity_cli};

#[test]
fn help_succeeds_and_missing_input_fails() {
    assert!(run_pdf_fidelity_cli(["--help"]).is_ok());
    assert!(run_pdf_fidelity_cli(["--in-process"]).is_err());
}

#[test]
fn load_resumed_cases_ignores_corrupt_tail_line() {
    let path = std::env::temp_dir().join(format!("rocx-pdf-resume-{}.jsonl", std::process::id()));
    fs::write(
        &path,
        "{\"key\":\"a::rocx::sandbox-stress\",\"fixture\":\"a\",\"engine\":\"rocx\",\"mode\":\"sandbox-stress\",\"verdict\":\"pass\",\"duration_ms\":5}\n{truncated\n",
    )
    .unwrap();
    let map = load_resumed_cases(&path).expect("load resume");
    assert_eq!(map.len(), 1);
    assert!(map.contains_key("a::rocx::sandbox-stress"));
    let _ = fs::remove_file(&path);
}
