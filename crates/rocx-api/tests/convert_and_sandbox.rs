#![forbid(unsafe_code)]

//! External Milestone 9 integration suite pinning multi-format markup-aware conversions,
//! Keep-Standard `.docx` invariants, sandbox/symlink confinement, and hostile script defenses.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use rocx_api::{
    ApiConfig, ApiError, ConnectOptions, ControlErrorCode, ConvertFormat, ConvertOptions,
    DocxClient, MAX_SCRIPT_BYTES, MAX_SCRIPT_STEPS, SCRIPT_SCHEMA_VERSION, ScriptRunOptions,
    ScriptStepStatus, SetSelectionParams, TextQueryOptions, convert_bytes, convert_file,
    load_script_file, parse_script_json, run_script,
};
use rocx_commands::{
    CommandError, ControlServer, ControlServerConfig, EditorSession, MAX_COMMAND_PARAMS_DEPTH,
    PathSandbox, QueuedDocumentHost, SessionConfig,
};
use rocx_contracts::{AuthorIdentity, EngineError, MarkupViewMode, ResourceLimits};
use rocx_io::{IoError, MarkdownExportOptions, TemplateOpenMode};
use rocx_store::{
    OoxmlPackage, PackageKind, embedded_default_normal_dotx, read_zip_bounded,
    validate_package_invariants,
};
use serde_json::{Value, json};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rust_docx_m9_convert_{prefix}_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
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

struct LivePump {
    running: Arc<AtomicBool>,
    server: ControlServer,
    pump: Option<std::thread::JoinHandle<()>>,
}

impl LivePump {
    fn start(profile_dir: &Path, instance_id: &str) -> (Self, u16) {
        let (host_client, mut inbox) = QueuedDocumentHost::pair(32);
        let running = Arc::new(AtomicBool::new(true));
        let flag = Arc::clone(&running);
        let pump = std::thread::spawn(move || {
            let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
            while flag.load(Ordering::Acquire) {
                if inbox.drain_on_main_thread(&mut session) == 0 {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            inbox.drain_on_main_thread(&mut session);
        });
        let server = ControlServer::start_with_client(
            ControlServerConfig {
                bind_host: "127.0.0.1".to_owned(),
                bind_port: 0,
                profile_dir: profile_dir.to_path_buf(),
                instance_id: instance_id.to_owned(),
                ..ControlServerConfig::default()
            },
            host_client,
        )
        .expect("start ControlServer");
        let port = server.local_addr().port();
        (
            Self {
                running,
                server,
                pump: Some(pump),
            },
            port,
        )
    }
}

impl Drop for LivePump {
    fn drop(&mut self) {
        self.server.stop();
        self.running.store(false, Ordering::Release);
        if let Some(handle) = self.pump.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(windows)]
use std::fs::remove_dir as remove_dir_link;
#[cfg(unix)]
use std::fs::remove_file as remove_dir_link;

#[cfg(windows)]
fn create_dir_link(target_dir: &Path, link_dir: &Path) {
    let output = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &link_dir.to_string_lossy(),
            &target_dir.to_string_lossy(),
        ])
        .output()
        .expect("invoke mklink /J");
    assert!(
        output.status.success(),
        "mklink /J failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
fn create_dir_link(target_dir: &Path, link_dir: &Path) {
    std::os::unix::fs::symlink(target_dir, link_dir).expect("create dir symlink");
}

#[cfg(windows)]
fn create_file_symlink_if_supported(target_file: &Path, link_file: &Path) -> bool {
    std::os::windows::fs::symlink_file(target_file, link_file).is_ok()
}

#[cfg(unix)]
fn create_file_symlink_if_supported(target_file: &Path, link_file: &Path) -> bool {
    std::os::unix::fs::symlink(target_file, link_file).is_ok()
}

fn assert_keep_standard_docx_bytes(bytes: &[u8], expected_kind: PackageKind) {
    let zip = read_zip_bounded(bytes, &ResourceLimits::DEFAULT).expect("read zip bounded");
    assert!(
        !zip.entries.iter().any(|entry| {
            let lower = entry.key.to_ascii_lowercase();
            lower.contains("version") || lower.contains("customxml")
        }),
        "Keep-Standard violation: unexpected custom/version part in zip"
    );
    let (pkg, _) =
        OoxmlPackage::from_bytes(bytes, &ResourceLimits::DEFAULT).expect("parse OOXML package");
    assert_eq!(pkg.package_kind(), expected_kind);
    assert!(pkg.raw_parts().is_empty());
    validate_package_invariants(&pkg).expect("validate package invariants");
}

fn build_tracked_and_commented_docx(output_path: &Path, sandbox: &PathSandbox) -> Vec<u8> {
    let mut client = DocxClient::new_blank(ApiConfig {
        sandbox: sandbox.clone(),
        author: Some(AuthorIdentity::new("Alice", Some("A")).expect("author")),
        ..ApiConfig::default()
    })
    .expect("new_blank");

    client
        .insert_text("KeptClause RemovedClause")
        .expect("insert base");
    client
        .set_selection(SetSelectionParams::range_in_paragraph(0, 0, 10))
        .expect("select KeptClause");
    client
        .create_comment("Verify legal wording")
        .expect("create_comment");

    client
        .set_track_changes(true)
        .expect("enable track changes");
    client
        .set_selection(SetSelectionParams::at_paragraph(0, 11))
        .expect("caret before RemovedClause");
    client.insert_text("AddedClause ").expect("tracked insert");
    client
        .set_selection(SetSelectionParams::range_in_paragraph(0, 23, 36))
        .expect("select RemovedClause");
    client.delete_backward().expect("tracked delete");

    let saved_path = client.save_as(output_path).expect("save tracked docx");
    let bytes = std::fs::read(saved_path).expect("read saved tracked docx");
    assert_keep_standard_docx_bytes(&bytes, PackageKind::Document);
    bytes
}

fn pdf_to_markdown_text(pdf_bytes: &[u8], opts: &ConvertOptions) -> String {
    let (md_bytes, _) = convert_bytes(ConvertFormat::Pdf, pdf_bytes, ConvertFormat::Markdown, opts)
        .expect("pdf -> markdown");
    String::from_utf8(md_bytes).expect("utf8 markdown from pdf")
}

#[test]
fn multi_format_conversion_honors_markup_modes_and_keeps_docx_standard() {
    let temp = TempDirGuard::new("formats");
    let work_dir = temp.path().join("work");
    std::fs::create_dir_all(&work_dir).expect("create work dir");

    let sandbox = PathSandbox::confined(vec![work_dir.clone()], vec![work_dir.clone()]);
    let tracked_path = work_dir.join("tracked.docx");
    let tracked_bytes = build_tracked_and_commented_docx(&tracked_path, &sandbox);

    let base_opts = ConvertOptions {
        sandbox: sandbox.clone(),
        bundled_fonts_only: true,
        markdown_options: MarkdownExportOptions {
            escape_markdown: false,
            ..MarkdownExportOptions::default()
        },
        ..ConvertOptions::default()
    };

    verify_pdf_markup_mode_conversions(&work_dir, &tracked_path, &tracked_bytes, &base_opts);
    verify_markdown_docx_roundtrip(&work_dir, &tracked_path, &base_opts);
    verify_dotx_to_docx_conversion(&work_dir, &sandbox, &base_opts);
}

fn verify_pdf_markup_mode_conversions(
    work_dir: &Path,
    tracked_path: &Path,
    tracked_bytes: &[u8],
    base_opts: &ConvertOptions,
) {
    let all_pdf_path = work_dir.join("all_markup.pdf");
    let all_opts = ConvertOptions {
        markup_mode: MarkupViewMode::AllMarkup,
        ..base_opts.clone()
    };
    let all_rep = convert_file(tracked_path, &all_pdf_path, None, None, &all_opts)
        .expect("convert tracked.docx -> all_markup.pdf");
    let all_pdf = std::fs::read(&all_pdf_path).expect("read all_markup.pdf");
    assert!(all_pdf.starts_with(b"%PDF-1."));
    assert!(all_pdf.windows(5).any(|w| w == b"%%EOF"));
    assert!(all_rep.page_count.is_some_and(|n| n >= 1));
    assert_eq!(all_rep.bytes_written, all_pdf.len());

    let no_pdf_path = work_dir.join("no_markup.pdf");
    let no_opts = ConvertOptions {
        markup_mode: MarkupViewMode::NoMarkup,
        ..base_opts.clone()
    };
    let no_rep = convert_file(tracked_path, &no_pdf_path, None, None, &no_opts)
        .expect("convert tracked.docx -> no_markup.pdf");
    let no_pdf = std::fs::read(&no_pdf_path).expect("read no_markup.pdf");
    assert!(no_pdf.starts_with(b"%PDF-1."));
    assert!(no_pdf.windows(5).any(|w| w == b"%%EOF"));
    assert!(no_rep.page_count.is_some_and(|n| n >= 1));
    assert_ne!(all_pdf, no_pdf);

    let orig_opts = ConvertOptions {
        markup_mode: MarkupViewMode::Original,
        ..base_opts.clone()
    };
    let (orig_pdf, _) = convert_bytes(
        ConvertFormat::Docx,
        tracked_bytes,
        ConvertFormat::Pdf,
        &orig_opts,
    )
    .expect("convert tracked bytes -> Original pdf");
    assert_ne!(no_pdf, orig_pdf);

    let all_pdf_text = pdf_to_markdown_text(&all_pdf, base_opts);
    let no_pdf_text = pdf_to_markdown_text(&no_pdf, base_opts);
    let orig_pdf_text = pdf_to_markdown_text(&orig_pdf, base_opts);
    assert!(all_pdf_text.contains("AddedClause"));
    assert!(all_pdf_text.contains("RemovedClause"));
    assert!(no_pdf_text.contains("AddedClause"));
    assert!(!no_pdf_text.contains("RemovedClause"));
    assert!(!orig_pdf_text.contains("AddedClause"));
    assert!(orig_pdf_text.contains("RemovedClause"));
}

fn verify_markdown_docx_roundtrip(
    work_dir: &Path,
    tracked_path: &Path,
    base_opts: &ConvertOptions,
) {
    let no_opts = ConvertOptions {
        markup_mode: MarkupViewMode::NoMarkup,
        ..base_opts.clone()
    };
    let md_path = work_dir.join("exported.md");
    let md_rep = convert_file(tracked_path, &md_path, None, None, &no_opts)
        .expect("convert tracked.docx -> exported.md");
    assert_eq!(md_rep.input_format, ConvertFormat::Docx);
    assert_eq!(md_rep.output_format, ConvertFormat::Markdown);
    let md_text = std::fs::read_to_string(&md_path).expect("read exported.md");
    assert!(md_text.contains("KeptClause"));
    assert!(md_text.contains("AddedClause"));
    assert!(!md_text.contains("RemovedClause"));

    let from_md_docx = work_dir.join("from_md.docx");
    let docx_rep = convert_file(&md_path, &from_md_docx, None, None, base_opts)
        .expect("convert exported.md -> from_md.docx");
    assert_eq!(docx_rep.input_format, ConvertFormat::Markdown);
    assert_eq!(docx_rep.output_format, ConvertFormat::Docx);
    let from_md_bytes = std::fs::read(&from_md_docx).expect("read from_md.docx");
    assert_eq!(docx_rep.bytes_written, from_md_bytes.len());
    assert_keep_standard_docx_bytes(&from_md_bytes, PackageKind::Document);
}

fn verify_dotx_to_docx_conversion(
    work_dir: &Path,
    sandbox: &PathSandbox,
    base_opts: &ConvertOptions,
) {
    let dotx_path = work_dir.join("template.dotx");
    let dotx_bytes = embedded_default_normal_dotx()
        .to_bytes()
        .expect("normal dotx bytes");
    std::fs::write(&dotx_path, &dotx_bytes).expect("write template.dotx");
    let from_dotx_docx = work_dir.join("from_dotx.docx");
    let dotx_opts = ConvertOptions {
        template_open_mode: TemplateOpenMode::OpenAsNewDocument,
        ..base_opts.clone()
    };
    let dotx_rep = convert_file(&dotx_path, &from_dotx_docx, None, None, &dotx_opts)
        .expect("convert template.dotx -> from_dotx.docx");
    assert_eq!(dotx_rep.input_format, ConvertFormat::Dotx);
    assert_eq!(dotx_rep.output_format, ConvertFormat::Docx);
    let from_dotx_bytes = std::fs::read(&from_dotx_docx).expect("read from_dotx.docx");
    assert_keep_standard_docx_bytes(&from_dotx_bytes, PackageKind::Document);

    let opened_from_dotx = DocxClient::open(
        &from_dotx_docx,
        ApiConfig {
            sandbox: sandbox.clone(),
            ..ApiConfig::default()
        },
    )
    .expect("open converted docx");
    assert_eq!(
        opened_from_dotx
            .session()
            .expect("session")
            .package()
            .package_kind(),
        PackageKind::Document
    );
}

fn assert_dir_has_only_expected(dir: &Path, expected_names: &[&str]) {
    let mut actual: Vec<String> = std::fs::read_dir(dir)
        .expect("read_dir")
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    actual.sort();
    let mut expected: Vec<String> = expected_names.iter().map(|s| (*s).to_owned()).collect();
    expected.sort();
    assert_eq!(
        actual,
        expected,
        "unexpected artifacts in {}",
        dir.display()
    );
}

fn verify_open_and_convert_sandbox_failures(
    read_dir: &Path,
    write_dir: &Path,
    outside_dir: &Path,
    sandbox: &PathSandbox,
) {
    let valid_docx = read_dir.join("valid.docx");
    let valid_md = read_dir.join("valid.md");
    let corrupt_docx = read_dir.join("corrupt.docx");
    let outside_docx = outside_dir.join("secret.docx");
    let outside_md = outside_dir.join("secret.md");

    let blank_bytes = OoxmlPackage::new_blank().to_bytes().expect("blank bytes");
    std::fs::write(&valid_docx, &blank_bytes).expect("write valid.docx");
    std::fs::write(&valid_md, b"# Clean\n").expect("write valid.md");
    std::fs::write(&corrupt_docx, b"not-a-zip-archive").expect("write corrupt.docx");
    std::fs::write(&outside_docx, &blank_bytes).expect("write outside.docx");
    std::fs::write(&outside_md, b"# Secret\n").expect("write outside.md");

    let existing_target = write_dir.join("keep.docx");
    std::fs::write(&existing_target, b"untouched").expect("seed keep.docx");

    verify_open_sandbox_denials(read_dir, &valid_docx, &corrupt_docx, &outside_docx, sandbox);
    verify_convert_link_and_traversal_denials(
        read_dir,
        write_dir,
        outside_dir,
        &valid_md,
        &outside_md,
        &existing_target,
        sandbox,
    );
    verify_convert_size_and_corrupt_denials(
        write_dir,
        &valid_docx,
        &corrupt_docx,
        &existing_target,
        sandbox,
    );
    assert_dir_has_only_expected(write_dir, &["keep.docx"]);
}

fn verify_open_sandbox_denials(
    read_dir: &Path,
    valid_docx: &Path,
    corrupt_docx: &Path,
    outside_docx: &Path,
    sandbox: &PathSandbox,
) {
    let api_cfg = ApiConfig {
        sandbox: sandbox.clone(),
        ..ApiConfig::default()
    };
    assert!(matches!(
        DocxClient::open(outside_docx, api_cfg.clone()),
        Err(ApiError::Command(CommandError::SandboxViolation(_)))
    ));
    assert!(matches!(
        DocxClient::open(read_dir.join("../outside/secret.docx"), api_cfg.clone()),
        Err(ApiError::Command(CommandError::SandboxViolation(_)))
    ));
    assert!(matches!(
        DocxClient::open(Path::new(r"\\evil-server\share\doc.docx"), api_cfg.clone()),
        Err(ApiError::Command(CommandError::SandboxViolation(_)))
    ));
    assert!(matches!(
        DocxClient::open(read_dir.join("CON"), api_cfg.clone()),
        Err(ApiError::Command(CommandError::SandboxViolation(_)))
    ));
    assert!(DocxClient::open(corrupt_docx, api_cfg.clone()).is_err());

    let tiny_api_cfg = ApiConfig {
        resource_limits: ResourceLimits {
            max_package_bytes: 8,
            ..ResourceLimits::DEFAULT
        },
        ..api_cfg
    };
    assert!(matches!(
        DocxClient::open(valid_docx, tiny_api_cfg),
        Err(ApiError::Command(CommandError::Engine(
            EngineError::ResourceLimitExceeded(_)
        )))
    ));
}

fn verify_convert_link_and_traversal_denials(
    read_dir: &Path,
    write_dir: &Path,
    outside_dir: &Path,
    valid_md: &Path,
    outside_md: &Path,
    existing_target: &Path,
    sandbox: &PathSandbox,
) {
    let conv_opts = ConvertOptions {
        sandbox: sandbox.clone(),
        ..ConvertOptions::default()
    };
    let junc_read = read_dir.join("junc_read");
    create_dir_link(outside_dir, &junc_read);
    assert!(matches!(
        DocxClient::open(
            junc_read.join("secret.docx"),
            ApiConfig {
                sandbox: sandbox.clone(),
                ..ApiConfig::default()
            }
        ),
        Err(ApiError::Command(CommandError::SandboxViolation(_)))
    ));
    assert!(matches!(
        convert_file(
            &junc_read.join("secret.md"),
            &write_dir.join("blocked_junc_read.docx"),
            None,
            None,
            &conv_opts
        ),
        Err(ApiError::Command(CommandError::SandboxViolation(_)))
    ));

    let junc_write = write_dir.join("junc_write");
    create_dir_link(outside_dir, &junc_write);
    assert!(matches!(
        convert_file(
            valid_md,
            &junc_write.join("escaped.docx"),
            None,
            None,
            &conv_opts
        ),
        Err(ApiError::Command(CommandError::SandboxViolation(_)))
    ));
    assert!(!outside_dir.join("escaped.docx").exists());

    let sym_read = read_dir.join("sym_read.md");
    if create_file_symlink_if_supported(outside_md, &sym_read) {
        assert!(matches!(
            convert_file(
                &sym_read,
                &write_dir.join("blocked_sym_read.docx"),
                None,
                None,
                &conv_opts
            ),
            Err(ApiError::Command(CommandError::SandboxViolation(_)))
        ));
    }

    let sym_write = write_dir.join("sym_write.docx");
    if create_file_symlink_if_supported(existing_target, &sym_write) {
        assert!(matches!(
            convert_file(valid_md, &sym_write, None, None, &conv_opts),
            Err(ApiError::Command(CommandError::SandboxViolation(_)))
        ));
        assert_eq!(std::fs::read(existing_target).expect("read"), b"untouched");
    }

    for (src, dst) in [
        (outside_md.to_path_buf(), write_dir.join("blocked_out.docx")),
        (
            valid_md.to_path_buf(),
            outside_dir.join("blocked_write.docx"),
        ),
        (
            read_dir.join("../outside/secret.md"),
            write_dir.join("blocked_trav.docx"),
        ),
    ] {
        assert!(matches!(
            convert_file(&src, &dst, None, None, &conv_opts),
            Err(ApiError::Command(CommandError::SandboxViolation(_)))
        ));
    }

    remove_dir_link(&junc_read).expect("remove read directory link");
    remove_dir_link(&junc_write).expect("remove write directory link");
    let _ = std::fs::remove_file(&sym_read);
    let _ = std::fs::remove_file(&sym_write);
}

fn verify_convert_size_and_corrupt_denials(
    write_dir: &Path,
    valid_docx: &Path,
    corrupt_docx: &Path,
    existing_target: &Path,
    sandbox: &PathSandbox,
) {
    let conv_opts = ConvertOptions {
        sandbox: sandbox.clone(),
        ..ConvertOptions::default()
    };
    let tiny_conv_opts = ConvertOptions {
        resource_limits: ResourceLimits {
            max_package_bytes: 8,
            ..ResourceLimits::DEFAULT
        },
        ..conv_opts.clone()
    };
    assert!(matches!(
        convert_file(
            valid_docx,
            &write_dir.join("too_big.md"),
            None,
            None,
            &tiny_conv_opts
        ),
        Err(ApiError::Command(CommandError::Engine(
            EngineError::ResourceLimitExceeded(_)
        )))
    ));
    assert!(matches!(
        convert_bytes(
            ConvertFormat::Markdown,
            b"# Exceeds eight bytes",
            ConvertFormat::Docx,
            &tiny_conv_opts
        ),
        Err(ApiError::Command(CommandError::Engine(
            EngineError::ResourceLimitExceeded(_)
        )))
    ));
    assert!(matches!(
        convert_file(
            corrupt_docx,
            existing_target,
            Some(ConvertFormat::Docx),
            Some(ConvertFormat::Markdown),
            &conv_opts
        ),
        Err(ApiError::Command(CommandError::Io(IoError::Store(_))))
    ));
    assert_eq!(std::fs::read(existing_target).expect("read"), b"untouched");
}

fn nested_json_object(depth: usize) -> Value {
    let mut cur = Value::Null;
    for _ in 0..depth {
        let mut map = serde_json::Map::new();
        map.insert("n".to_owned(), cur);
        cur = Value::Object(map);
    }
    cur
}

fn verify_hostile_script_parsing_and_loading(
    read_dir: &Path,
    outside_dir: &Path,
    sandbox: &PathSandbox,
) {
    verify_hostile_script_json_parsing();
    verify_hostile_script_file_loading(read_dir, outside_dir, sandbox);
}

fn verify_hostile_script_json_parsing() {
    let wrong_ver = json!({
        "version": SCRIPT_SCHEMA_VERSION + 1,
        "steps": [{ "command": "doc.wordCount" }]
    });
    assert!(matches!(
        parse_script_json(wrong_ver.to_string().as_bytes()),
        Err(ApiError::Script(_))
    ));

    let empty_steps = json!({ "version": SCRIPT_SCHEMA_VERSION, "steps": [] });
    assert!(matches!(
        parse_script_json(empty_steps.to_string().as_bytes()),
        Err(ApiError::Script(_))
    ));

    let too_many_steps: Vec<Value> = (0..=MAX_SCRIPT_STEPS)
        .map(|_| json!({ "command": "doc.wordCount", "params": {} }))
        .collect();
    let over_steps = json!({ "version": SCRIPT_SCHEMA_VERSION, "steps": too_many_steps });
    assert!(matches!(
        parse_script_json(over_steps.to_string().as_bytes()),
        Err(ApiError::Script(_))
    ));

    let over_bytes = vec![b' '; MAX_SCRIPT_BYTES + 1];
    assert!(matches!(
        parse_script_json(&over_bytes),
        Err(ApiError::Script(_))
    ));

    let too_deep = json!({
        "version": SCRIPT_SCHEMA_VERSION,
        "steps": [{ "command": "doc.wordCount", "params": nested_json_object(MAX_COMMAND_PARAMS_DEPTH + 1) }]
    });
    assert!(matches!(
        parse_script_json(too_deep.to_string().as_bytes()),
        Err(ApiError::Script(_))
    ));

    let mut deep_arr = Value::Null;
    for _ in 0..=MAX_COMMAND_PARAMS_DEPTH {
        deep_arr = Value::Array(vec![deep_arr]);
    }
    let too_deep_arr = json!({
        "version": SCRIPT_SCHEMA_VERSION,
        "steps": [{ "command": "doc.wordCount", "params": deep_arr }]
    });
    assert!(matches!(
        parse_script_json(too_deep_arr.to_string().as_bytes()),
        Err(ApiError::Script(_))
    ));

    for bad_json in [
        br#"{invalid json"#.as_slice(),
        br#"{"schemaVersion":1,"steps":[{"command":"doc.wordCount"}]}"#,
        br#"{"version":1,"extraField":true,"steps":[{"command":"doc.wordCount"}]}"#,
        br#"{"version":1,"steps":[{"command":"bad command"}]}"#,
        br#"{"version":1,"steps":[{"id":"bad\nid","command":"doc.wordCount"}]}"#,
    ] {
        assert!(
            matches!(parse_script_json(bad_json), Err(ApiError::Script(_))),
            "expected malformed/hostile script payload to fail"
        );
    }
}

fn verify_hostile_script_file_loading(read_dir: &Path, outside_dir: &Path, sandbox: &PathSandbox) {
    let valid_script = br#"{"version":1,"steps":[{"command":"doc.wordCount","params":{}}]}"#;
    let outside_script = outside_dir.join("outside.json");
    let huge_script = read_dir.join("huge_script.json");
    let allowed_script = read_dir.join("allowed_script.json");
    std::fs::write(&outside_script, valid_script).expect("write outside script");
    std::fs::write(&huge_script, vec![b' '; MAX_SCRIPT_BYTES + 1]).expect("write huge script");
    std::fs::write(&allowed_script, valid_script).expect("write allowed script");

    assert!(matches!(
        load_script_file(&outside_script, sandbox),
        Err(ApiError::Command(CommandError::SandboxViolation(_)))
    ));
    assert!(matches!(
        load_script_file(&read_dir.join("../outside/outside.json"), sandbox),
        Err(ApiError::Command(CommandError::SandboxViolation(_)))
    ));

    let junc_script_dir = read_dir.join("junc_script");
    create_dir_link(outside_dir, &junc_script_dir);
    assert!(matches!(
        load_script_file(&junc_script_dir.join("outside.json"), sandbox),
        Err(ApiError::Command(CommandError::SandboxViolation(_)))
    ));
    remove_dir_link(&junc_script_dir).expect("remove script directory link");

    let sym_script = read_dir.join("sym_script.json");
    if create_file_symlink_if_supported(&allowed_script, &sym_script) {
        assert!(matches!(
            load_script_file(&sym_script, sandbox),
            Err(ApiError::Command(CommandError::SandboxViolation(_)))
        ));
        let _ = std::fs::remove_file(&sym_script);
    }

    assert!(matches!(
        load_script_file(&huge_script, sandbox),
        Err(ApiError::Command(CommandError::Engine(
            EngineError::ResourceLimitExceeded(_)
        )))
    ));
}

fn verify_script_execution_and_live_replay_protection(profile_dir: &Path) {
    let mut headless = DocxClient::new_blank(ApiConfig::default()).expect("new_blank");
    let rev0 = headless.snapshot().expect("snap 0").revision;
    let mixed = parse_script_json(
        br#"{
            "version": 1,
            "steps": [
                { "id": "ins1", "command": "edit.insertText", "params": { "text": "Hello " } },
                { "id": "bad", "command": "edit.insertText", "params": {} },
                { "id": "ins2", "command": "edit.insertText", "params": { "text": "World" } }
            ]
        }"#,
    )
    .expect("parse mixed");

    let dry_rep = run_script(
        &mut headless,
        &mixed,
        &ScriptRunOptions {
            stop_on_error: true,
            dry_run: true,
            request_id_prefix: None,
        },
    )
    .expect("dry_run");
    assert_eq!(dry_rep.executed, 0);
    assert_eq!(dry_rep.succeeded, 3);
    assert_eq!(headless.snapshot().expect("snap dry").revision, rev0);
    assert_eq!(
        headless
            .get_text(TextQueryOptions::default())
            .expect("text after dry")
            .text,
        ""
    );

    let stop_rep = run_script(
        &mut headless,
        &mixed,
        &ScriptRunOptions {
            stop_on_error: true,
            dry_run: false,
            request_id_prefix: Some("stop-mode".to_owned()),
        },
    )
    .expect("stop_on_error run");
    assert_eq!(stop_rep.executed, 2);
    assert_eq!(stop_rep.succeeded, 1);
    assert_eq!(stop_rep.failed, 1);
    assert_eq!(stop_rep.skipped, 1);
    assert_eq!(stop_rep.results[0].status, ScriptStepStatus::Executed);
    assert_eq!(stop_rep.results[1].status, ScriptStepStatus::Failed);
    assert_eq!(stop_rep.results[2].status, ScriptStepStatus::Skipped);
    assert_eq!(
        headless
            .get_text(TextQueryOptions::default())
            .expect("text after stop")
            .text,
        "Hello "
    );

    let cont_rep = run_script(
        &mut headless,
        &mixed,
        &ScriptRunOptions {
            stop_on_error: false,
            dry_run: false,
            request_id_prefix: Some("cont-mode".to_owned()),
        },
    )
    .expect("continue run");
    assert_eq!(cont_rep.executed, 3);
    assert_eq!(cont_rep.succeeded, 2);
    assert_eq!(cont_rep.failed, 1);
    assert_eq!(cont_rep.skipped, 0);
    assert_eq!(
        headless
            .get_text(TextQueryOptions::default())
            .expect("text after cont")
            .text,
        "Hello Hello World"
    );

    let (_pump, port) = LivePump::start(profile_dir, "replay-check");
    let mut live = DocxClient::connect(ConnectOptions {
        port,
        profile_dir: Some(profile_dir.to_path_buf()),
        instance_id: Some("replay-check".to_owned()),
        ..ConnectOptions::default()
    })
    .expect("connect live");

    let live_script = parse_script_json(
        br#"{
            "version": 1,
            "steps": [
                { "command": "edit.insertText", "params": { "text": "Once" } },
                { "command": "doc.wordCount", "params": {} }
            ]
        }"#,
    )
    .expect("parse live script");
    let fixed = ScriptRunOptions {
        stop_on_error: true,
        dry_run: false,
        request_id_prefix: Some("e2e-fixed".to_owned()),
    };
    let first = run_script(&mut live, &live_script, &fixed).expect("first live run");
    assert_eq!(first.succeeded, 2);
    assert_eq!(
        first.results[0].request_id.as_deref(),
        Some("e2e-fixed-step-0")
    );
    assert_eq!(first.results[1].request_id, None);

    let replay = run_script(&mut live, &live_script, &fixed).expect("replayed live run");
    assert_eq!(replay.results[0].status, ScriptStepStatus::Failed);
    assert_eq!(
        replay.results[0].error_code,
        Some(ControlErrorCode::Rejected)
    );
    assert_eq!(replay.results[1].status, ScriptStepStatus::Skipped);
    assert_eq!(
        live.get_text(TextQueryOptions::default())
            .expect("live text unchanged by replay")
            .text,
        "Once"
    );
}

#[test]
fn sandbox_and_hostile_inputs_fail_closed_across_convert_open_and_scripts() {
    let temp = TempDirGuard::new("sandbox_hostile");
    let read_dir = temp.path().join("read");
    let write_dir = temp.path().join("write");
    let outside_dir = temp.path().join("outside");
    let control_profile = temp.path().join("profile");
    for dir in [&read_dir, &write_dir, &outside_dir, &control_profile] {
        std::fs::create_dir_all(dir).expect("create dir");
    }

    let sandbox = PathSandbox::confined(vec![read_dir.clone()], vec![write_dir.clone()]);
    verify_open_and_convert_sandbox_failures(&read_dir, &write_dir, &outside_dir, &sandbox);
    verify_hostile_script_parsing_and_loading(&read_dir, &outside_dir, &sandbox);
    verify_script_execution_and_live_replay_protection(&control_profile);
}
