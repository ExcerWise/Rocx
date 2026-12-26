#![forbid(unsafe_code)]

//! Subprocess integration tests for `rocx-cli` deterministic exit codes (`0/2/3/4/5`),
//! strict single-object JSON output, and sandbox/symlink confinement.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use rocx_api::{
    ApiConfig, ControlErrorCode, DocxClient, MAX_COMMAND_PARAMS_DEPTH, PathSandbox, ResourceLimits,
    ScriptRunReport, ScriptStepStatus,
};
use rocx_commands::{
    ControlServer, ControlServerConfig, EditorSession, QueuedDocumentHost, SessionConfig,
};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, PackageKind, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, read_zip_bounded, serialize_ooxml_part,
    validate_package_invariants, write_zip_deterministic,
};
use serde::Deserialize;
use serde_json::{Value, json};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rust_docx_cli_e2e_{prefix}_{}_{}",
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

        let running = Arc::new(AtomicBool::new(true));
        let flag = Arc::clone(&running);
        let pump = std::thread::spawn(move || {
            let mut session = EditorSession::new_blank(SessionConfig::default()).expect("session");
            while flag.load(Ordering::Acquire) {
                if inbox.drain_on_main_thread(&mut session) == 0 {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            inbox.drain_on_main_thread(&mut session);
        });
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

fn cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_rocx-cli")
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(cli_bin())
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("spawn rocx-cli")
}

fn assert_exit_code(output: &Output, expected: i32, context: &str) {
    assert_eq!(
        output.status.code(),
        Some(expected),
        "{context}: expected exit {expected}, got {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn parse_single_json_object(stdout: &[u8], context: &str) -> Value {
    let raw = std::str::from_utf8(stdout)
        .unwrap_or_else(|err| panic!("{context}: non-UTF-8 stdout: {err}"));
    let trimmed = raw.trim();
    assert!(
        trimmed.starts_with('{') && trimmed.ends_with('}'),
        "{context}: expected single JSON object on stdout, got `{raw}`"
    );
    assert!(
        !trimmed.contains('\n'),
        "{context}: expected single-line JSON on stdout, got `{raw}`"
    );
    let mut de = serde_json::Deserializer::from_str(trimmed);
    let value = Value::deserialize(&mut de)
        .unwrap_or_else(|err| panic!("{context}: invalid JSON on stdout: {err}\nraw: {raw}"));
    de.end()
        .unwrap_or_else(|err| panic!("{context}: trailing non-JSON text on stdout: {err}"));
    assert!(
        value.is_object(),
        "{context}: stdout JSON must be an object, got {value}"
    );
    value
}

fn assert_keep_standard_docx(path: &Path) {
    let bytes = std::fs::read(path).expect("read .docx");
    let zip = read_zip_bounded(&bytes, &ResourceLimits::DEFAULT).expect("read_zip_bounded");
    assert!(
        !zip.entries.iter().any(|entry| {
            let lower = entry.key.to_ascii_lowercase();
            lower.contains("version") || lower.contains("customxml")
        }),
        "Keep-Standard violation in {}",
        path.display()
    );
    for odf_part in [
        "mimetype",
        "content.xml",
        "styles.xml",
        "meta.xml",
        "settings.xml",
        "META-INF/manifest.xml",
    ] {
        assert!(
            zip.get(odf_part).is_none(),
            "Keep-Standard .docx `{}` must not contain ODF entry `{odf_part}`",
            path.display()
        );
    }
    let (pkg, _) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("OoxmlPackage");
    assert_eq!(pkg.package_kind(), PackageKind::Document);
    assert!(pkg.raw_parts().is_empty());
    validate_package_invariants(&pkg).expect("validate_package_invariants");
}

fn assert_no_tmp_files(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let text = name.to_string_lossy();
        assert!(
            !text.ends_with(".tmp"),
            "leftover .tmp file `{}` in `{}`",
            text,
            dir.display()
        );
        if path.is_dir() && !entry.file_type().is_ok_and(|ft| ft.is_symlink()) {
            assert_no_tmp_files(&path);
        }
    }
}

#[cfg(windows)]
use std::fs::remove_dir as remove_dir_link;
#[cfg(unix)]
use std::fs::remove_file as remove_dir_link;

#[cfg(windows)]
fn create_dir_link(target_dir: &Path, link_dir: &Path) {
    let output = Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &link_dir.to_string_lossy(),
            &target_dir.to_string_lossy(),
        ])
        .output()
        .expect("invoke cmd /C mklink /J");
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

fn write_rich_inspect_docx(path: &Path) {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
          <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
          <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
        </w:styles>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
          <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Section One</w:t></w:r></w:p>
          <w:p><w:r><w:t>Body text here.</w:t></w:r></w:p>
          <w:tbl><w:tr><w:tc><w:p><w:r><w:t>CellA</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>CellB</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
        </w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip rich docx");
    std::fs::write(path, bytes).expect("write rich docx");
}

fn write_locked_sdt_docx(path: &Path) {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt></w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip locked sdt docx");
    std::fs::write(path, bytes).expect("write locked sdt docx");
}

fn write_tracked_changes_docx(path: &Path) {
    let mut client = DocxClient::new_blank(ApiConfig::default()).expect("blank client");
    client
        .insert_text("KeptWord RemovedWord")
        .expect("insert base");
    client
        .set_track_changes(true)
        .expect("enable track changes");
    client
        .set_selection(rocx_api::SetSelectionParams::at_paragraph(0, 9))
        .expect("caret after KeptWord");
    client.insert_text("InsertedWord ").expect("tracked insert");
    client
        .set_selection(rocx_api::SetSelectionParams::range_in_paragraph(0, 22, 33))
        .expect("select RemovedWord");
    client.delete_backward().expect("tracked delete");
    client.save_as(path).expect("save tracked.docx");
}

fn verify_exit_0_help_version_and_convert(work_dir: &Path) {
    let help = run_cli(&["--help"]);
    assert_exit_code(&help, 0, "--help");
    assert!(String::from_utf8_lossy(&help.stdout).contains("SUBCOMMANDS:"));
    assert!(help.stderr.is_empty());

    for flag in ["-V", "--version"] {
        let ver = run_cli(&[flag]);
        assert_exit_code(&ver, 0, flag);
        assert!(String::from_utf8_lossy(&ver.stdout).starts_with("rocx-cli "));
        assert!(ver.stderr.is_empty());
    }

    let md_in = work_dir.join("notes.md");
    let docx_out = work_dir.join("notes.docx");
    std::fs::write(&md_in, b"# Title\n\nBody paragraph.\n").expect("write notes.md");
    let work_str = work_dir.to_string_lossy().into_owned();
    let md_conv = run_cli(&[
        "convert",
        &md_in.to_string_lossy(),
        &docx_out.to_string_lossy(),
        "--automation-read-root",
        &work_str,
        "--automation-write-root",
        &work_str,
        "--json",
    ]);
    assert_exit_code(&md_conv, 0, "convert md -> docx");
    assert!(md_conv.stderr.is_empty());
    let conv_json = parse_single_json_object(&md_conv.stdout, "convert md -> docx");
    assert_eq!(conv_json["inputFormat"], json!("markdown"));
    assert_eq!(conv_json["outputFormat"], json!("docx"));
    assert!(conv_json["bytesWritten"].as_u64().is_some_and(|n| n > 0));
    assert_keep_standard_docx(&docx_out);

    verify_exit_0_odt_convert_inspect_and_run(work_dir, &work_str, &docx_out);
    verify_exit_0_pdf_markup_divergence(work_dir, &work_str);
}

fn verify_exit_0_odt_convert_inspect_and_run(work_dir: &Path, work_str: &str, docx_in: &Path) {
    let odt_out = work_dir.join("notes.odt");
    let to_odt = run_cli(&[
        "convert",
        &docx_in.to_string_lossy(),
        &odt_out.to_string_lossy(),
        "--from",
        "docx",
        "--to",
        "odt",
        "--automation-read-root",
        work_str,
        "--automation-write-root",
        work_str,
        "--json",
    ]);
    assert_exit_code(&to_odt, 0, "convert docx -> odt");
    assert!(to_odt.stderr.is_empty());
    let to_odt_json = parse_single_json_object(&to_odt.stdout, "convert docx -> odt");
    assert_eq!(to_odt_json["inputFormat"], json!("docx"));
    assert_eq!(to_odt_json["outputFormat"], json!("odt"));
    assert!(to_odt_json["bytesWritten"].as_u64().is_some_and(|n| n > 0));

    let odt_bytes = std::fs::read(&odt_out).expect("read notes.odt");
    assert!(
        rocx_io::odt::package::sniff_odt_zip_magic(&odt_bytes),
        "notes.odt must start with valid ODT ZIP mimetype magic bytes"
    );
    let odt_zip = read_zip_bounded(&odt_bytes, &ResourceLimits::DEFAULT).expect("read odt zip");
    assert!(odt_zip.get("content.xml").is_some());

    let docx_from_odt = work_dir.join("from_notes_odt.docx");
    let to_docx = run_cli(&[
        "convert",
        &odt_out.to_string_lossy(),
        &docx_from_odt.to_string_lossy(),
        "--from",
        "odt",
        "--to",
        "docx",
        "--automation-read-root",
        work_str,
        "--automation-write-root",
        work_str,
        "--json",
    ]);
    assert_exit_code(&to_docx, 0, "convert odt -> docx");
    assert!(to_docx.stderr.is_empty());
    let to_docx_json = parse_single_json_object(&to_docx.stdout, "convert odt -> docx");
    assert_eq!(to_docx_json["inputFormat"], json!("odt"));
    assert_eq!(to_docx_json["outputFormat"], json!("docx"));
    assert_keep_standard_docx(&docx_from_odt);

    let inspect_odt = run_cli(&[
        "inspect",
        &odt_out.to_string_lossy(),
        "--summary",
        "--text",
        "--automation-read-root",
        work_str,
        "--json",
    ]);
    assert_exit_code(&inspect_odt, 0, "inspect notes.odt");
    assert!(inspect_odt.stderr.is_empty());
    let inspect_json = parse_single_json_object(&inspect_odt.stdout, "inspect notes.odt");
    assert_eq!(inspect_json["summary"]["openedFormatId"], json!("odt"));
    assert_eq!(inspect_json["summary"]["requiresSaveAs"], json!(false));
    assert_eq!(inspect_json["summary"]["lossySource"], json!(false));
    assert!(
        inspect_json["text"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("Title") && t.contains("Body paragraph."))
    );

    let script_path = work_dir.join("odt_script.json");
    let saved_odt = work_dir.join("script_saved.odt");
    std::fs::write(
        &script_path,
        br#"{
            "version": 1,
            "steps": [
                { "id": "s1", "command": "edit.insertText", "params": { "text": "ODT Run " } },
                { "id": "s2", "command": "doc.wordCount", "params": {} }
            ]
        }"#,
    )
    .expect("write odt_script.json");

    let run_odt = run_cli(&[
        "run",
        "--script",
        &script_path.to_string_lossy(),
        &odt_out.to_string_lossy(),
        "--save",
        &saved_odt.to_string_lossy(),
        "--automation-read-root",
        work_str,
        "--automation-write-root",
        work_str,
        "--json",
    ]);
    assert_exit_code(&run_odt, 0, "run on notes.odt --save script_saved.odt");
    assert!(run_odt.stderr.is_empty());
    let run_rep: ScriptRunReport = serde_json::from_value(parse_single_json_object(
        &run_odt.stdout,
        "run on notes.odt",
    ))
    .expect("ScriptRunReport");
    assert_eq!(run_rep.executed, 2);
    assert_eq!(run_rep.succeeded, 2);
    assert_eq!(run_rep.failed, 0);

    let saved_odt_bytes = std::fs::read(&saved_odt).expect("read script_saved.odt");
    assert!(rocx_io::odt::package::sniff_odt_zip_magic(&saved_odt_bytes));
    let inspect_saved = run_cli(&[
        "inspect",
        &saved_odt.to_string_lossy(),
        "--text",
        "--automation-read-root",
        work_str,
        "--json",
    ]);
    assert_exit_code(&inspect_saved, 0, "inspect script_saved.odt");
    let saved_json = parse_single_json_object(&inspect_saved.stdout, "inspect script_saved.odt");
    assert!(
        saved_json["text"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("ODT Run "))
    );
}

fn verify_exit_0_pdf_markup_divergence(work_dir: &Path, work_str: &str) {
    let tracked_docx = work_dir.join("tracked.docx");
    write_tracked_changes_docx(&tracked_docx);
    let pdf_all = work_dir.join("all.pdf");
    let pdf_none = work_dir.join("none.pdf");

    let out_all = run_cli(&[
        "convert",
        &tracked_docx.to_string_lossy(),
        &pdf_all.to_string_lossy(),
        "--markup-mode",
        "all",
        "--bundled-fonts-only",
        "--automation-read-root",
        work_str,
        "--automation-write-root",
        work_str,
        "--json",
    ]);
    assert_exit_code(&out_all, 0, "convert pdf allMarkup");
    assert!(out_all.stderr.is_empty());
    let all_rep = parse_single_json_object(&out_all.stdout, "convert pdf allMarkup");
    assert_eq!(all_rep["outputFormat"], json!("pdf"));
    assert!(all_rep["pageCount"].as_u64().is_some_and(|n| n >= 1));

    let out_none = run_cli(&[
        "convert",
        &tracked_docx.to_string_lossy(),
        &pdf_none.to_string_lossy(),
        "--markup-mode",
        "none",
        "--bundled-fonts-only",
        "--automation-read-root",
        work_str,
        "--automation-write-root",
        work_str,
        "--json",
    ]);
    assert_exit_code(&out_none, 0, "convert pdf noMarkup");
    assert!(out_none.stderr.is_empty());
    let _ = parse_single_json_object(&out_none.stdout, "convert pdf noMarkup");

    let all_bytes = std::fs::read(&pdf_all).expect("read all.pdf");
    let none_bytes = std::fs::read(&pdf_none).expect("read none.pdf");
    assert!(all_bytes.starts_with(b"%PDF-1."));
    assert!(none_bytes.starts_with(b"%PDF-1."));
    assert_ne!(all_bytes, none_bytes);

    let opts = rocx_api::ConvertOptions {
        sandbox: PathSandbox::confined(vec![work_dir.to_path_buf()], Vec::new()),
        bundled_fonts_only: true,
        ..rocx_api::ConvertOptions::default()
    };
    let (all_md_bytes, _) = rocx_api::convert_bytes(
        rocx_api::ConvertFormat::Pdf,
        &all_bytes,
        rocx_api::ConvertFormat::Markdown,
        &opts,
    )
    .expect("all.pdf -> md");
    let (none_md_bytes, _) = rocx_api::convert_bytes(
        rocx_api::ConvertFormat::Pdf,
        &none_bytes,
        rocx_api::ConvertFormat::Markdown,
        &opts,
    )
    .expect("none.pdf -> md");
    let all_md = String::from_utf8(all_md_bytes).expect("utf8 all md");
    let none_md = String::from_utf8(none_md_bytes).expect("utf8 none md");
    assert!(all_md.contains("InsertedWord") && all_md.contains("RemovedWord"));
    assert!(none_md.contains("InsertedWord") && !none_md.contains("RemovedWord"));
}

fn verify_exit_0_inspect_and_run(work_dir: &Path) {
    let rich_docx = work_dir.join("rich.docx");
    write_rich_inspect_docx(&rich_docx);
    let work_str = work_dir.to_string_lossy().into_owned();

    let inspect_out = run_cli(&[
        "inspect",
        &rich_docx.to_string_lossy(),
        "--text",
        "--outline",
        "--paragraphs",
        "--tables",
        "--selection",
        "--automation-read-root",
        &work_str,
        "--json",
    ]);
    assert_exit_code(&inspect_out, 0, "inspect --text --outline ...");
    assert!(inspect_out.stderr.is_empty());
    let inspected = parse_single_json_object(&inspect_out.stdout, "inspect rich.docx");
    assert!(inspected.get("summary").is_none());
    assert!(
        inspected["text"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("Section One") && t.contains("Body text here."))
    );
    assert_eq!(inspected["outline"]["totalEntries"], json!(1));
    assert_eq!(inspected["tables"]["totalTables"], json!(1));
    assert!(
        inspected["paragraphs"]["totalParagraphs"]
            .as_u64()
            .is_some()
    );
    assert_eq!(inspected["selection"]["isCollapsed"], json!(true));

    let script_path = work_dir.join("ok_script.json");
    let saved_path = work_dir.join("script_saved.docx");
    std::fs::write(
        &script_path,
        br#"{
            "version": 1,
            "steps": [
                { "id": "s1", "command": "edit.insertText", "params": { "text": "Scripted Content" } },
                { "id": "s2", "command": "doc.wordCount", "params": {} }
            ]
        }"#,
    )
    .expect("write ok_script.json");

    let run_out = run_cli(&[
        "run",
        "--script",
        &script_path.to_string_lossy(),
        "--save",
        &saved_path.to_string_lossy(),
        "--automation-read-root",
        &work_str,
        "--automation-write-root",
        &work_str,
        "--json",
    ]);
    assert_exit_code(&run_out, 0, "run --script --save --json");
    assert!(run_out.stderr.is_empty());
    let run_val = parse_single_json_object(&run_out.stdout, "run ok_script");
    let report: ScriptRunReport = serde_json::from_value(run_val).expect("ScriptRunReport");
    assert_eq!(report.executed, 2);
    assert_eq!(report.succeeded, 2);
    assert_eq!(report.failed, 0);
    assert!(saved_path.is_file());
    assert_keep_standard_docx(&saved_path);

    let saved_inspect = run_cli(&[
        "inspect",
        &saved_path.to_string_lossy(),
        "--text",
        "--automation-read-root",
        &work_str,
        "--json",
    ]);
    assert_exit_code(&saved_inspect, 0, "inspect saved script output");
    let saved_json = parse_single_json_object(&saved_inspect.stdout, "inspect saved script");
    assert_eq!(saved_json["text"]["text"], json!("Scripted Content"));
}

fn nested_json_object(depth: usize) -> Value {
    let mut current = Value::Null;
    for _ in 0..depth {
        let mut map = serde_json::Map::new();
        map.insert("n".to_owned(), current);
        current = Value::Object(map);
    }
    current
}

fn verify_exit_2_bad_requests(work_dir: &Path) {
    let md_in = work_dir.join("notes.md");
    let doc_out = work_dir.join("never.docx");
    let bad_json = work_dir.join("malformed.json");
    let deep_json = work_dir.join("deep.json");
    std::fs::write(&bad_json, b"{bad json").expect("write malformed.json");
    let deep_payload = json!({
        "version": 1,
        "steps": [{ "command": "doc.wordCount", "params": nested_json_object(MAX_COMMAND_PARAMS_DEPTH + 1) }]
    });
    std::fs::write(&deep_json, deep_payload.to_string()).expect("write deep.json");

    let rich_docx = work_dir.join("rich.docx");
    let live_prof = work_dir.join("exit2_live_prof");
    std::fs::create_dir_all(&live_prof).expect("create live_prof");
    let (_pump, live_port) = LivePump::start(&live_prof, "exit2-story");
    let connect_arg = format!("127.0.0.1:{live_port}");
    let prof_str = live_prof.to_string_lossy().into_owned();
    let md_in_str = md_in.to_string_lossy().into_owned();
    let doc_out_str = doc_out.to_string_lossy().into_owned();
    let rich_str = rich_docx.to_string_lossy().into_owned();
    let bad_str = bad_json.to_string_lossy().into_owned();
    let deep_str = deep_json.to_string_lossy().into_owned();

    let cases: [(&str, Vec<&str>); 9] = [
        ("unknown flag", vec!["inspect", "--bogus-flag"]),
        ("removed mcp subcommand", vec!["mcp"]),
        (
            "invalid --to format",
            vec!["convert", &md_in_str, &doc_out_str, "--to", "xml"],
        ),
        ("missing --script", vec!["run", &rich_str]),
        (
            "malformed script json",
            vec!["run", "--script", &bad_str, "--json"],
        ),
        (
            "depth > 32 script params",
            vec!["run", "--script", &deep_str, "--json"],
        ),
        (
            "--story all duplicate --story",
            vec!["inspect", &rich_str, "--story", "all", "--story", "body"],
        ),
        (
            "--story all on run subcommand",
            vec!["run", "--script", &deep_str, "--story", "all"],
        ),
        (
            "--story all with --connect",
            vec![
                "inspect",
                "--connect",
                &connect_arg,
                "--profile-dir",
                &prof_str,
                "--instance",
                "exit2-story",
                "--text",
                "--story",
                "all",
                "--json",
            ],
        ),
    ];

    for (label, args) in cases {
        let out = run_cli(&args);
        assert_exit_code(&out, 2, label);
        assert!(out.stdout.is_empty(), "{label}: stdout must be empty");
        assert!(!out.stderr.is_empty(), "{label}: stderr must explain error");
    }
}

fn verify_exit_3_sandbox_symlinks_and_auth(
    read_dir: &Path,
    write_dir: &Path,
    outside_dir: &Path,
    profile_dir: &Path,
) {
    let valid_md = read_dir.join("allowed.md");
    let outside_md = outside_dir.join("secret.md");
    std::fs::write(&valid_md, b"# Allowed\n").expect("write allowed.md");
    std::fs::write(&outside_md, b"# Secret\n").expect("write secret.md");

    let ro = read_dir.to_string_lossy().into_owned();
    let rw = write_dir.to_string_lossy().into_owned();

    // Out-of-root read, out-of-root write, and `..` traversal.
    for (label, inp, outp) in [
        (
            "out-of-root read",
            outside_md.clone(),
            write_dir.join("a.docx"),
        ),
        (
            "out-of-root write",
            valid_md.clone(),
            outside_dir.join("b.docx"),
        ),
        (
            "traversal read",
            read_dir.join("../outside/secret.md"),
            write_dir.join("c.docx"),
        ),
        (
            "traversal write",
            valid_md.clone(),
            write_dir.join("../outside/d.docx"),
        ),
    ] {
        let out = run_cli(&[
            "convert",
            &inp.to_string_lossy(),
            &outp.to_string_lossy(),
            "--automation-read-root",
            &ro,
            "--automation-write-root",
            &rw,
            "--json",
        ]);
        assert_exit_code(&out, 3, label);
        assert!(out.stdout.is_empty());
        assert!(!out.stderr.is_empty());
    }

    verify_exit_3_links(read_dir, write_dir, outside_dir, &valid_md, &outside_md);
    verify_exit_3_connect_auth(profile_dir);

    assert_no_tmp_files(read_dir);
    assert_no_tmp_files(write_dir);
    assert_no_tmp_files(outside_dir);
    assert_no_tmp_files(profile_dir);
}

fn verify_exit_3_links(
    read_dir: &Path,
    write_dir: &Path,
    outside_dir: &Path,
    valid_md: &Path,
    outside_md: &Path,
) {
    let ro = read_dir.to_string_lossy().into_owned();
    let rw = write_dir.to_string_lossy().into_owned();

    let junc_read = read_dir.join("junc_read");
    create_dir_link(outside_dir, &junc_read);
    let junc_read_out = run_cli(&[
        "convert",
        &junc_read.join("secret.md").to_string_lossy(),
        &write_dir.join("junc_r.docx").to_string_lossy(),
        "--automation-read-root",
        &ro,
        "--automation-write-root",
        &rw,
    ]);
    assert_exit_code(&junc_read_out, 3, "junction read escape");
    assert!(junc_read_out.stdout.is_empty());

    let junc_write = write_dir.join("junc_write");
    create_dir_link(outside_dir, &junc_write);
    let junc_write_out = run_cli(&[
        "convert",
        &valid_md.to_string_lossy(),
        &junc_write.join("escaped.docx").to_string_lossy(),
        "--automation-read-root",
        &ro,
        "--automation-write-root",
        &rw,
    ]);
    assert_exit_code(&junc_write_out, 3, "junction write escape");
    assert!(!outside_dir.join("escaped.docx").exists());

    let sym_read = read_dir.join("sym_secret.md");
    if create_file_symlink_if_supported(outside_md, &sym_read) {
        let sym_read_out = run_cli(&[
            "convert",
            &sym_read.to_string_lossy(),
            &write_dir.join("sym_r.docx").to_string_lossy(),
            "--automation-read-root",
            &ro,
            "--automation-write-root",
            &rw,
        ]);
        assert_exit_code(&sym_read_out, 3, "file symlink read escape");
        assert!(sym_read_out.stdout.is_empty());
    }

    let keep_target = write_dir.join("keep.docx");
    std::fs::write(&keep_target, b"untouched").expect("write keep.docx");
    let sym_write = write_dir.join("sym_keep.docx");
    if create_file_symlink_if_supported(&keep_target, &sym_write) {
        let sym_write_out = run_cli(&[
            "convert",
            &valid_md.to_string_lossy(),
            &sym_write.to_string_lossy(),
            "--automation-read-root",
            &ro,
            "--automation-write-root",
            &rw,
        ]);
        assert_exit_code(&sym_write_out, 3, "file symlink write escape");
        assert_eq!(
            std::fs::read(&keep_target).expect("read keep"),
            b"untouched"
        );
    }

    remove_dir_link(&junc_read).expect("remove read directory link");
    remove_dir_link(&junc_write).expect("remove write directory link");
    let _ = std::fs::remove_file(&sym_read);
    let _ = std::fs::remove_file(&sym_write);
}

fn verify_exit_3_connect_auth(profile_dir: &Path) {
    let valid_hex = "0123456789abcdef".repeat(4);
    let prof_str = profile_dir.to_string_lossy().into_owned();

    // Non-loopback host with valid key/profile must fail with Exit 3 (DisallowedHost).
    let evil = run_cli(&[
        "inspect",
        "--connect",
        "evil.example:9000",
        "--profile-dir",
        &prof_str,
        "--key-hex",
        &valid_hex,
        "--json",
    ]);
    assert_exit_code(&evil, 3, "non-loopback evil.example:9000");
    assert!(evil.stdout.is_empty());
    assert!(!evil.stderr.is_empty());

    // Missing control-key file in empty profile_dir must fail with Exit 3.
    let missing_key = run_cli(&[
        "inspect",
        "--connect",
        "127.0.0.1:49999",
        "--profile-dir",
        &prof_str,
        "--instance",
        "nonexistent",
        "--json",
    ]);
    assert_exit_code(&missing_key, 3, "missing control-key file");
    assert!(missing_key.stdout.is_empty());
    assert!(!missing_key.stderr.is_empty());
}

fn verify_exit_4_document_and_script_failures(work_dir: &Path) {
    let missing_docx = work_dir.join("does_not_exist.docx");
    let miss_out = run_cli(&["inspect", &missing_docx.to_string_lossy(), "--json"]);
    assert_exit_code(&miss_out, 4, "missing file inspect");
    assert!(miss_out.stdout.is_empty());
    assert!(!miss_out.stderr.is_empty());

    let corrupt_docx = work_dir.join("corrupt.docx");
    std::fs::write(&corrupt_docx, b"not a zip package").expect("write corrupt.docx");
    let corrupt_out = run_cli(&["inspect", &corrupt_docx.to_string_lossy(), "--json"]);
    assert_exit_code(&corrupt_out, 4, "corrupt docx inspect");
    assert!(corrupt_out.stdout.is_empty());
    assert!(!corrupt_out.stderr.is_empty());

    let locked_docx = work_dir.join("locked.docx");
    write_locked_sdt_docx(&locked_docx);
    let insert_script = work_dir.join("insert_locked.json");
    let unsaved = work_dir.join("should_not_save.docx");
    std::fs::write(
        &insert_script,
        br#"{
            "version": 1,
            "steps": [
                { "id": "locked-1", "command": "edit.insertText", "params": { "text": "Blocked" } }
            ]
        }"#,
    )
    .expect("write insert_locked.json");
    let locked_run = run_cli(&[
        "run",
        "--script",
        &insert_script.to_string_lossy(),
        &locked_docx.to_string_lossy(),
        "--save",
        &unsaved.to_string_lossy(),
        "--json",
    ]);
    assert_exit_code(&locked_run, 4, "edit.insertText on locked content control");
    assert!(!unsaved.exists());
    assert!(
        !locked_run.stderr.is_empty()
            && String::from_utf8_lossy(&locked_run.stderr).contains("script step(s) failed"),
        "expected step-failure diagnostic on stderr for locked content control"
    );
    let locked_val = parse_single_json_object(&locked_run.stdout, "locked script report");
    let locked_rep: ScriptRunReport = serde_json::from_value(locked_val).expect("locked report");
    assert_eq!(locked_rep.failed, 1);
    assert_eq!(locked_rep.results[0].status, ScriptStepStatus::Failed);
    assert_eq!(
        locked_rep.results[0].error_code,
        Some(ControlErrorCode::Rejected)
    );
    assert_eq!(
        locked_rep.results[0].reason_key.as_deref(),
        Some("disabledReason.contentLocked")
    );

    let unknown_script = work_dir.join("unknown_step.json");
    std::fs::write(
        &unknown_script,
        br#"{ "version": 1, "steps": [{ "command": "doc.unknownStep", "params": {} }] }"#,
    )
    .expect("write unknown_step.json");
    let unknown_run = run_cli(&[
        "run",
        "--script",
        &unknown_script.to_string_lossy(),
        "--json",
    ]);
    assert_exit_code(&unknown_run, 4, "unknown command step");
    assert!(
        !unknown_run.stderr.is_empty()
            && String::from_utf8_lossy(&unknown_run.stderr).contains("script step(s) failed"),
        "expected step-failure diagnostic on stderr for unknown command step"
    );
    let unknown_val = parse_single_json_object(&unknown_run.stdout, "unknown step report");
    let unknown_rep: ScriptRunReport = serde_json::from_value(unknown_val).expect("unknown report");
    assert_eq!(unknown_rep.failed, 1);
    assert_eq!(unknown_rep.results[0].status, ScriptStepStatus::Failed);
    assert_eq!(
        unknown_rep.results[0].error_code,
        Some(ControlErrorCode::UnknownCommand)
    );
}

fn verify_exit_5_connection_refused() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let unused_port = listener.local_addr().expect("local addr").port();
    drop(listener);

    let connect_arg = format!("127.0.0.1:{unused_port}");
    let key_hex = "0123456789abcdef".repeat(4);
    let out = run_cli(&[
        "inspect",
        "--connect",
        &connect_arg,
        "--key-hex",
        &key_hex,
        "--json",
    ]);
    assert_exit_code(&out, 5, "closed loopback port connection refused");
    assert!(out.stdout.is_empty());
    assert!(!out.stderr.is_empty());
}

#[test]
fn cli_subprocesses_emit_deterministic_exit_codes_and_pure_json() {
    let temp = TempDirGuard::new("exit_codes");
    let work_dir = temp.path().join("work");
    let read_dir = temp.path().join("read");
    let write_dir = temp.path().join("write");
    let outside_dir = temp.path().join("outside");
    let profile_dir = temp.path().join("profile");
    for dir in [&work_dir, &read_dir, &write_dir, &outside_dir, &profile_dir] {
        std::fs::create_dir_all(dir).expect("create test dir");
    }

    verify_exit_0_help_version_and_convert(&work_dir);
    verify_exit_0_inspect_and_run(&work_dir);
    verify_exit_2_bad_requests(&work_dir);
    verify_exit_3_sandbox_symlinks_and_auth(&read_dir, &write_dir, &outside_dir, &profile_dir);
    verify_exit_4_document_and_script_failures(&work_dir);
    verify_exit_5_connection_refused();
    assert_no_tmp_files(temp.path());
}

#[test]
fn m20_cli_convert_end_to_end_across_all_formats() {
    let temp = TempDirGuard::new("m20_cli_convert");
    let work_dir = temp.path().join("work");
    std::fs::create_dir_all(&work_dir).expect("create work dir");
    let work_str = work_dir.to_string_lossy().into_owned();

    let md_in = work_dir.join("seed.md");
    let docx_seed = work_dir.join("seed.docx");
    std::fs::write(&md_in, b"# M20 CLI Convert\n\nEnd-to-end verification.\n").expect("write md");

    let seed_out = run_cli(&[
        "convert",
        &md_in.to_string_lossy(),
        &docx_seed.to_string_lossy(),
        "--automation-read-root",
        &work_str,
        "--automation-write-root",
        &work_str,
        "--json",
    ]);
    assert_exit_code(&seed_out, 0, "seed md -> docx");
    assert_keep_standard_docx(&docx_seed);

    for (ext, flag, expected_json_fmt) in [
        ("odt", "odt", "odt"),
        ("rtf", "rtf", "rtf"),
        ("txt", "txt", "txt"),
        ("html", "html", "html"),
        ("epub", "epub", "epub"),
        ("pdf", "pdf", "pdf"),
    ] {
        let exported = work_dir.join(format!("out.{ext}"));
        let exp = run_cli(&[
            "convert",
            &docx_seed.to_string_lossy(),
            &exported.to_string_lossy(),
            "--from",
            "docx",
            "--to",
            flag,
            "--bundled-fonts-only",
            "--automation-read-root",
            &work_str,
            "--automation-write-root",
            &work_str,
            "--json",
        ]);
        assert_exit_code(&exp, 0, &format!("convert docx -> {ext}"));
        assert!(exp.stderr.is_empty());
        let exp_json = parse_single_json_object(&exp.stdout, &format!("json docx -> {ext}"));
        assert_eq!(exp_json["inputFormat"], json!("docx"));
        assert_eq!(exp_json["outputFormat"], json!(expected_json_fmt));
        assert!(exp_json["bytesWritten"].as_u64().is_some_and(|n| n > 0));
        assert!(exported.exists());

        let round_docx = work_dir.join(format!("round_{ext}.docx"));
        let imp = run_cli(&[
            "convert",
            &exported.to_string_lossy(),
            &round_docx.to_string_lossy(),
            "--from",
            flag,
            "--to",
            "docx",
            "--automation-read-root",
            &work_str,
            "--automation-write-root",
            &work_str,
            "--json",
        ]);
        assert_exit_code(&imp, 0, &format!("convert {ext} -> docx"));
        assert!(imp.stderr.is_empty());
        let imp_json = parse_single_json_object(&imp.stdout, &format!("json {ext} -> docx"));
        assert_eq!(imp_json["inputFormat"], json!(expected_json_fmt));
        assert_eq!(imp_json["outputFormat"], json!("docx"));
        assert_keep_standard_docx(&round_docx);
        let round_bytes = std::fs::read(&round_docx).expect("read round docx");
        let (round_pkg, _) =
            OoxmlPackage::from_bytes(&round_bytes, &ResourceLimits::DEFAULT).expect("open round");
        let round_xml = serialize_ooxml_part(round_pkg.main_part())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .expect("serialize round main");
        assert!(
            round_xml.contains("M20 CLI Convert") && round_xml.contains("End-to-end verification."),
            "round-tripped {ext} -> docx lost body text: {round_xml}"
        );
    }

    // Verify CLI convert auto-detection without explicit --from / --to flags on M20 formats.
    let auto_html = work_dir.join("auto_out.html");
    let auto_exp = run_cli(&[
        "convert",
        &docx_seed.to_string_lossy(),
        &auto_html.to_string_lossy(),
        "--automation-read-root",
        &work_str,
        "--automation-write-root",
        &work_str,
        "--json",
    ]);
    assert_exit_code(&auto_exp, 0, "auto convert docx -> html");
    let auto_exp_json = parse_single_json_object(&auto_exp.stdout, "auto docx -> html");
    assert_eq!(auto_exp_json["inputFormat"], json!("docx"));
    assert_eq!(auto_exp_json["outputFormat"], json!("html"));

    let auto_back = work_dir.join("auto_round_rtf.docx");
    let rtf_src = work_dir.join("out.rtf");
    let auto_imp = run_cli(&[
        "convert",
        &rtf_src.to_string_lossy(),
        &auto_back.to_string_lossy(),
        "--automation-read-root",
        &work_str,
        "--automation-write-root",
        &work_str,
        "--json",
    ]);
    assert_exit_code(&auto_imp, 0, "auto convert rtf -> docx");
    let auto_imp_json = parse_single_json_object(&auto_imp.stdout, "auto rtf -> docx");
    assert_eq!(auto_imp_json["inputFormat"], json!("rtf"));
    assert_eq!(auto_imp_json["outputFormat"], json!("docx"));
    assert_keep_standard_docx(&auto_back);

    assert_no_tmp_files(&work_dir);
}
