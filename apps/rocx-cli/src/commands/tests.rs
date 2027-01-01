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

#[test]
fn compliance_list_export_validate_and_check_run_end_to_end() {
    let tmp = std::env::temp_dir().join(format!("rocx_cli_comp_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).expect("mkdir");

    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = crate::run_args_with_writers(
        ["rocx-cli", "compliance", "list", "--json"]
            .into_iter()
            .map(str::to_owned),
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::Success);
    let listed: serde_json::Value = serde_json::from_slice(&out).expect("list json");
    assert_eq!(listed["packs"].as_array().unwrap().len(), 26);

    let export_path = tmp.join("abnt.json");
    out.clear();
    err.clear();
    let code = crate::run_args_with_writers(
        [
            "rocx-cli",
            "compliance",
            "export",
            "abnt.academic-2023",
            "--out",
            &export_path.to_string_lossy(),
            "--json",
        ]
        .into_iter()
        .map(str::to_owned),
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::Success);
    assert!(export_path.is_file());

    let custom_pack = tmp.join("custom.json");
    std::fs::write(
        &custom_pack,
        r#"{
            "schemaVersion": 2,
            "id": "cli.sample",
            "language": "en-US",
            "mode": "additive",
            "version": "1.0.0",
            "rules": [{
                "id": "cli.sample.r1",
                "domain": "writing",
                "title": "Ban utilize",
                "description": "Use use.",
                "sourceRef": "Style",
                "matcher": { "kind": "literal", "pattern": "utilize", "replacement": "use" }
            }]
        }"#,
    )
    .expect("write custom pack");

    out.clear();
    err.clear();
    let code = crate::run_args_with_writers(
        [
            "rocx-cli",
            "compliance",
            "validate",
            &custom_pack.to_string_lossy(),
            "--sample-text",
            "Do not utilize this.",
            "--sample-lang",
            "en-US",
            "--json",
        ]
        .into_iter()
        .map(str::to_owned),
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::Success);
    let val: serde_json::Value = serde_json::from_slice(&out).expect("validate json");
    assert_eq!(val["valid"], true);
    assert_eq!(val["sampleSpans"].as_array().unwrap().len(), 1);

    out.clear();
    err.clear();
    let code = crate::run_args_with_writers(
        [
            "rocx-cli",
            "compliance",
            "check",
            "--pack",
            &custom_pack.to_string_lossy(),
            "--enable-pack",
            "abnt.academic-2023",
            "--json",
        ]
        .into_iter()
        .map(str::to_owned),
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::Success);
    let report: serde_json::Value = serde_json::from_slice(&out).expect("check json");
    assert!(report["summary"]["total"].is_u64());

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn compliance_subcommands_text_output_and_error_paths_work() {
    let tmp = std::env::temp_dir().join(format!("rocx_cli_comp_txt_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).expect("mkdir");

    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = crate::run_args_with_writers(
        ["rocx-cli", "compliance", "list"]
            .into_iter()
            .map(str::to_owned),
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::Success);
    let listed = String::from_utf8_lossy(&out);
    assert!(listed.contains("abnt.academic-2023"));
    assert!(listed.contains("disabled"));

    let export_path = tmp.join("abnt_text.json");
    out.clear();
    err.clear();
    let code = crate::run_args_with_writers(
        [
            "rocx-cli",
            "compliance",
            "export",
            "abnt.academic-2023",
            "--out",
            &export_path.to_string_lossy(),
        ]
        .into_iter()
        .map(str::to_owned),
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::Success);
    assert!(String::from_utf8_lossy(&out).contains("abnt_text.json"));

    out.clear();
    err.clear();
    let code = crate::run_args_with_writers(
        ["rocx-cli", "compliance", "export", "abnt.academic-2023"]
            .into_iter()
            .map(str::to_owned),
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::Success);
    assert!(String::from_utf8_lossy(&out).contains("abnt.academic-2023"));

    out.clear();
    err.clear();
    let code = crate::run_args_with_writers(
        [
            "rocx-cli",
            "compliance",
            "validate",
            &export_path.to_string_lossy(),
            "--sample-text",
            "Conforme (SILVA, 2023).",
            "--sample-lang",
            "pt-BR",
        ]
        .into_iter()
        .map(str::to_owned),
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::Success);
    assert!(String::from_utf8_lossy(&out).starts_with("valid: abnt.academic-2023"));

    let custom_pack = tmp.join("txt_pack.json");
    std::fs::write(
        &custom_pack,
        r#"{
            "schemaVersion": 2,
            "id": "cli.txt",
            "language": "en-US",
            "mode": "additive",
            "version": "1.0.0",
            "rules": [{
                "id": "cli.txt.r1",
                "domain": "writing",
                "title": "Ban utilize",
                "description": "Use use.",
                "sourceRef": "Style",
                "matcher": { "kind": "literal", "pattern": "utilize", "replacement": "use" }
            }]
        }"#,
    )
    .expect("write pack");

    let doc_path = tmp.join("sample.docx");
    let mut client =
        rocx_api::DocxClient::new_blank(rocx_api::ApiConfig::default()).expect("blank");
    client
        .execute_json(
            "edit.insertText",
            serde_json::json!({ "text": "Please utilize this." }),
        )
        .expect("insert");
    client.save_as(&doc_path).expect("save docx");

    out.clear();
    err.clear();
    let code = crate::run_args_with_writers(
        [
            "rocx-cli",
            "compliance",
            "check",
            &doc_path.to_string_lossy(),
            "--pack",
            &custom_pack.to_string_lossy(),
            "--enable-pack",
            "abnt.academic-2023",
            "--domain",
            "writing",
        ]
        .into_iter()
        .map(str::to_owned),
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::Success);
    let check_out = String::from_utf8_lossy(&out);
    assert!(check_out.contains("total="));
    assert!(check_out.contains("cli.txt.r1"));

    out.clear();
    err.clear();
    let code = crate::run_args_with_writers(
        ["rocx-cli", "compliance", "export", "nonexistent.pack"]
            .into_iter()
            .map(str::to_owned),
        &mut out,
        &mut err,
    );
    assert_ne!(code, ExitCode::Success);
    assert!(!err.is_empty());

    let bad_pack = tmp.join("bad.json");
    std::fs::write(&bad_pack, "{ not valid json").expect("write bad json");
    out.clear();
    err.clear();
    let code = crate::run_args_with_writers(
        [
            "rocx-cli",
            "compliance",
            "validate",
            &bad_pack.to_string_lossy(),
        ]
        .into_iter()
        .map(str::to_owned),
        &mut out,
        &mut err,
    );
    assert_ne!(code, ExitCode::Success);
    assert!(!err.is_empty());

    let _ = std::fs::remove_dir_all(&tmp);
}
