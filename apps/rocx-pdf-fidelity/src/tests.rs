use std::process::ExitCode;

use super::run_args;

#[test]
fn help_exits_zero_and_invalid_flag_exits_nonzero() {
    assert_eq!(run_args(&["--help".to_owned()]), ExitCode::SUCCESS);
    assert_eq!(run_args(&["--not-a-flag".to_owned()]), ExitCode::FAILURE);
}
