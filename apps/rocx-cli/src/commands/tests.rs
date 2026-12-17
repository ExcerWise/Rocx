use rocx_api::AuthorIdentity;

use super::{build_api_config, build_automation_sandbox, report_api_error};
use crate::ExitCode;
use crate::cli::SandboxFlags;

#[test]
fn sandbox_and_api_config_helpers_enforce_confinement_and_author_validation() {
    let auto_default = build_automation_sandbox(&SandboxFlags::default());
    assert!(!auto_default.is_confined());

    let auto_confined = build_automation_sandbox(&SandboxFlags {
        confined: true,
        ..SandboxFlags::default()
    });
    assert!(auto_confined.is_confined());
    assert!(auto_confined.read_roots().is_empty());
    assert!(auto_confined.write_roots().is_empty());

    let bad_author = AuthorIdentity {
        name: "   ".to_owned(),
        initials: String::new(),
    };
    let err = build_api_config(auto_confined, None, Some(&bad_author), None, None)
        .expect_err("blank author must fail");
    let mut err_buf = Vec::new();
    assert_eq!(
        report_api_error(&mut err_buf, "test", &err),
        ExitCode::BadRequest
    );
    assert!(!err_buf.is_empty());
}
