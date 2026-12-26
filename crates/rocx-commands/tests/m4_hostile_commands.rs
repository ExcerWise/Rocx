#![forbid(unsafe_code)]

//! Milestone 4 integration test suite for hostile command parameters, sandbox confinement,
//! hostile clipboard payloads, and atomic panic rollback invariants.

use std::fs;
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use base64::Engine as _;
use rocx_commands::{
    ClipboardPayload, CommandError, CommandMeta, CommandRegistry, CommandRequest,
    DocumentSelection, EditorSession, MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_HTML_DEPTH,
    MAX_CLIPBOARD_IMAGE_BYTES, MAX_CLIPBOARD_NODES, MAX_COMMAND_PARAMS_DEPTH, PasteMode,
    PathSandbox, SessionConfig, import_clipboard_payload,
};
use rocx_contracts::{CommandId, MarkupFilter, ResourceLimits};
use rocx_io::{ImportOptions, import_odt_to_package, import_pdf_to_docx};
use rocx_layout::CaretPosition;
use rocx_review::MAX_COMMENT_TEXT_BYTES;
use rocx_store::{
    APP_PROPS_NS, CONTENT_TYPE_COMMENTS, CONTENT_TYPE_CORE_PROPERTIES, CONTENT_TYPE_DOCUMENT_MAIN,
    CONTENT_TYPE_EXTENDED_PROPERTIES, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, CP_NS, DC_NS, DCTERMS_NS, NodeKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
    OoxmlAttribute, OoxmlElement, OoxmlPackage, PrefixTag, REL_TYPE_COMMENTS,
    REL_TYPE_CORE_PROPERTIES, REL_TYPE_EXTENDED_PROPERTIES, REL_TYPE_IMAGE,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, StoryScope,
    TransactionOptions, TreeDocOp, WML_NS, XSI_NS, XmlNamespace, add_relationship,
    canonical_ooxml_fingerprint, canonical_ooxml_hash, ensure_settings_part,
    project_final_paragraph_text, read_zip_bounded, semantic_digest, upsert_settings_element,
    validate_package_invariants, write_zip_deterministic,
};
use serde_json::{Map, Value, json};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rust-docx-m4-hostile-{prefix}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create hostile test temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn new_confined_emoji_session(read_root: PathBuf, write_root: PathBuf) -> EditorSession {
    seeded_emoji_session(SessionConfig {
        sandbox: PathSandbox::confined(vec![read_root], vec![write_root]),
        ..SessionConfig::default()
    })
}

fn seeded_emoji_session(config: SessionConfig) -> EditorSession {
    let mut session = EditorSession::new_blank(config).expect("create confined blank session");
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "A😀B".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("seed emoji paragraph");
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: 1,
            },
        ))
        .expect("set caret before emoji");
    session
}

fn deeply_nested_json(depth: usize) -> Value {
    let mut current = json!("leaf");
    for _ in 0..depth {
        current = json!({ "nested": current });
    }
    current
}

fn hostile_object_payloads() -> Vec<Value> {
    let huge_text = "X".repeat(64 * 1024);
    let xml_control = "\u{0000}\u{0001}\u{000B}\u{000C}\u{001F}\u{FFFE}\u{FFFF}";
    let max_node = u64::MAX;

    let keys_int_neg_min: Value = json!({
        "paragraphId": i64::MIN,
        "anchorBlockId": -1,
        "anchorId": -1,
        "tableId": -1,
        "rowId": -1,
        "cellId": -1,
        "cellIds": [-1, i64::MIN],
        "drawingId": -1,
        "sdtId": -1,
        "rows": -5,
        "cols": i64::MIN,
        "offset": -1,
        "start": -10,
        "end": -2,
        "cursorUtf16": -1,
        "rowIndex": -1,
        "colIndex": -1,
        "widthTwips": i64::MIN,
        "widthEmu": i64::MIN,
        "heightEmu": -1,
        "left": i64::MIN,
        "top": -1,
        "right": i64::MAX,
        "bottom": u64::MAX,
        "sizePt": -999.0,
        "zoom": -5.0,
        "step": i64::MIN,
        "uiPriority": -1,
        "lineSpacing": -10,
    });

    let keys_huge_node_and_utf16: Value = json!({
        "paragraphId": max_node,
        "anchorBlockId": max_node,
        "anchorId": max_node,
        "tableId": max_node,
        "rowId": max_node,
        "cellId": max_node,
        "cellIds": [max_node, max_node],
        "drawingId": max_node,
        "sdtId": max_node,
        "rows": u64::MAX,
        "cols": i64::MAX,
        "offset": 2usize,
        "start": 2usize,
        "end": 999_999u64,
        "cursorUtf16": 2usize,
        "rowIndex": u64::MAX,
        "colIndex": u64::MAX,
        "widthTwips": i64::MAX,
        "widthEmu": i64::MAX,
        "heightEmu": i64::MAX,
        "columnWidthsTwips": [u64::MAX, i64::MIN],
        "widthsTwips": [i64::MAX, i64::MIN],
        "sizePt": f64::MAX,
        "zoom": 999_999.0,
        "step": u64::MAX,
    });

    let keys_wrong_types_and_ctrl: Value = json!({
        "text": xml_control,
        "path": xml_control,
        "templatesDir": 12345,
        "templateMode": true,
        "format": 999,
        "confirm": "yes",
        "styleId": xml_control,
        "name": xml_control,
        "kind": [],
        "basedOn": 42,
        "query": xml_control,
        "replacement": xml_control,
        "align": 123,
        "mode": true,
        "locale": xml_control,
        "direction": 99,
        "color": xml_control,
        "hex": "ZZZZZZ",
        "fontFamily": xml_control,
        "word": xml_control,
        "language": xml_control,
        "url": "javascript:alert(1)",
        "target": xml_control,
        "plainText": huge_text,
        "wordHtml": huge_text,
        "ooxmlFragment": huge_text,
        "pngBase64": "not-valid-base64!!!",
        "pngBytes": [-1, 300, "x"],
        "bytesBase64": "@@@",
        "bytes": [-1, 999],
        "contentType": 123,
        "rPr": "not-an-array",
        "pPr": 456,
        "borders": "bogus",
    });

    let keys_huge_strings: Value = json!({
        "text": huge_text,
        "path": huge_text,
        "styleId": huge_text,
        "name": huge_text,
        "query": huge_text,
        "replacement": huge_text,
        "locale": huge_text,
        "fontFamily": huge_text,
        "word": huge_text,
        "url": format!("https://example.com/{huge_text}"),
        "bookmarks": [huge_text],
        "rPr": [{ "local_name": xml_control, "attributes": { "val": xml_control } }],
        "pPr": [{ "local_name": xml_control, "attributes": { "val": xml_control } }],
    });

    let keys_bogus_nested: Value = {
        let mut map = Map::new();
        map.insert(
            "params".to_owned(),
            deeply_nested_json(MAX_COMMAND_PARAMS_DEPTH.max(64) + 6),
        );
        Value::Object(map)
    };

    vec![
        Value::Null,
        Value::Bool(true),
        json!(123),
        json!([]),
        json!("bogus"),
        json!(i64::MIN),
        json!(i64::MAX),
        json!(u64::MAX),
        json!({}),
        keys_int_neg_min,
        keys_huge_node_and_utf16,
        keys_wrong_types_and_ctrl,
        keys_huge_strings,
        keys_bogus_nested,
    ]
}

fn assert_package_valid(session: &EditorSession, context: &str) {
    validate_package_invariants(session.package())
        .unwrap_or_else(|err| panic!("package invariants broken after {context}: {err}"));
}

fn assert_hostile_command_sweep(
    meta: &CommandMeta,
    payloads: &[Value],
    read_dir: &Path,
    write_dir: &Path,
) {
    let config = SessionConfig {
        sandbox: PathSandbox::confined(vec![read_dir.to_path_buf()], vec![write_dir.to_path_buf()]),
        ..SessionConfig::default()
    };
    sweep_with_config(meta, payloads, &config);
}

fn sweep_with_config(meta: &CommandMeta, payloads: &[Value], config: &SessionConfig) {
    let mut session = seeded_emoji_session(config.clone());
    let cmd = CommandId::new(meta.id).expect("registry meta id must be valid CommandId");

    let _ = session.can_execute(&cmd);
    assert_package_valid(&session, meta.id);

    for (idx, payload) in payloads.iter().enumerate() {
        let res = session.execute_command(CommandRequest::new(cmd.clone(), payload.clone()));
        let _ = session.can_execute(&cmd);
        assert_package_valid(&session, &format!("{} payload #{idx}", meta.id));

        if res.is_ok() {
            // Keep baseline bounded across payloads when a command happened to accept large data.
            session = seeded_emoji_session(config.clone());
        }
    }
}

#[test]
fn hostile_params_never_panic() {
    let start = Instant::now();
    let root = TempDirGuard::new("params");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    fs::create_dir_all(&read_dir).expect("create read dir");
    fs::create_dir_all(&write_dir).expect("create write dir");

    let registry = CommandRegistry::default_builtin();
    let metas: Vec<CommandMeta> = registry.iter_meta().copied().collect();
    assert!(
        !metas.is_empty(),
        "default built-in command registry must not be empty"
    );

    let payloads = hostile_object_payloads();
    // Share the bundled font and codec registries as the host does across
    // windows. Every command still starts with a fresh document and history.
    let config = SessionConfig {
        sandbox: PathSandbox::confined(vec![read_dir.clone()], vec![write_dir.clone()]),
        font_registry: Some(std::sync::Arc::new(rocx_fonts::FontRegistry::new(
            rocx_fonts::DiscoveryMode::BundledOnly,
        ))),
        format_registry: Some(std::sync::Arc::new(
            rocx_io::FormatRegistry::with_builtin_codecs(),
        )),
        ..SessionConfig::default()
    };
    for meta in &metas {
        sweep_with_config(meta, &payloads, &config);
    }

    // Exercise explicit mid-surrogate UTF-16 selection offset (`2` inside `"A😀B"`) across commands.
    let mut surr_session = new_confined_emoji_session(read_dir.clone(), write_dir.clone());
    let p0 = surr_session.store().body().index().paragraphs()[0];
    let part_id = surr_session.package().main_part_id().clone();
    let mid_sel = DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id,
            paragraph_id: p0,
            utf16_offset: 2,
        },
    );
    let _ = surr_session.set_selection(mid_sel);
    for id_str in [
        "edit.insertText",
        "edit.deleteBackward",
        "edit.deleteForward",
        "text.bold",
        "proof.suggestionsAtCaret",
        "proof.replaceMisspelling",
        "doc.getSelection",
        "doc.setSelection",
    ] {
        let cmd = CommandId::new(id_str).expect("valid CommandId");
        let _ = surr_session.can_execute(&cmd);
        let _ = surr_session.execute_command(CommandRequest::new(
            cmd,
            json!({ "text": "Z", "replacement": "Z", "cursorUtf16": 2, "offset": 2, "start": 2, "end": 3, "paragraphIndex": 0, "anchorOffset": 2, "focusOffset": 3 }),
        ));
        assert_package_valid(&surr_session, id_str);
    }

    // Explicitly sweep all 7 `doc.*` query/selection commands with hostile/oversized/unknown/negative/empty payloads.
    let mut query_hostile_payloads = payloads;
    query_hostile_payloads.extend([
        json!({ "unknownParam": true }),
        json!({ "story": "NotAStory" }),
        json!({ "story": 123 }),
        json!({ "story": { "HeaderFooter": { "rel_id": "missing" } } }),
        json!({ "maxChars": -1 }),
        json!({ "maxChars": u64::MAX }),
        json!({ "offset": -1, "limit": -5, "includeRuns": "yes" }),
        json!({ "offset": u64::MAX, "limit": u64::MAX }),
        json!({ "maxCellsPerTable": -1 }),
        json!({ "maxCellsPerTable": u64::MAX }),
        json!({ "maxEntries": -1 }),
        json!({ "maxEntries": u64::MAX }),
        json!({ "paragraphIndex": -1, "anchorOffset": -1, "focusOffset": -1 }),
        json!({ "paragraphIndex": 0, "nodeId": 1 }),
        json!({ "paragraphIndex": 0, "focusParagraphIndex": 0, "focusNodeId": 1 }),
        json!({ "paragraphIndex": u64::MAX, "anchorOffset": u64::MAX, "focusOffset": u64::MAX }),
        json!({ "nodeId": u64::MAX, "focusNodeId": u64::MAX }),
        json!({ "prefix": 123 }),
        json!({ "prefix": "X".repeat(64 * 1024) }),
        json!({ "prefix": "\u{0000}\u{0001}" }),
    ]);
    let mut query_session = new_confined_emoji_session(read_dir, write_dir);
    let builtin = rocx_commands::builtin_registry();
    for query_id in [
        "doc.getText",
        "doc.getParagraphs",
        "doc.getTables",
        "doc.getOutline",
        "doc.getSelection",
        "doc.setSelection",
        "doc.listCommands",
    ] {
        let meta = builtin
            .meta(query_id)
            .expect("doc.* query command must exist in builtin_registry");
        assert!(!meta.mutates_document);
        let cmd = CommandId::new(query_id).expect("valid CommandId");
        for payload in &query_hostile_payloads {
            let _ = query_session.can_execute(&cmd);
            let _ =
                query_session.execute_command(CommandRequest::new(cmd.clone(), payload.clone()));
            assert_package_valid(&query_session, query_id);
        }
    }

    let elapsed = start.elapsed();
    assert!(
        elapsed.as_secs_f64() < 5.0,
        "hostile_params_never_panic took {elapsed:?}, expected < 5s"
    );
}

#[cfg(windows)]
fn create_dir_junction(target: &Path, link: &Path) {
    let output = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &link.to_string_lossy(),
            &target.to_string_lossy(),
        ])
        .output()
        .expect("invoke cmd mklink /J");
    assert!(
        output.status.success(),
        "mklink /J failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
fn create_dir_junction(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).expect("create dir symlink");
}

fn try_create_file_symlink(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }
}

fn attach_external_template(pkg: &mut OoxmlPackage, target: &str) {
    let mut alloc = rocx_store::NodeIdAllocator::new();
    let settings_id = ensure_settings_part(pkg).expect("ensure settings part");
    let rel_id = add_relationship(
        pkg,
        Some(&settings_id),
        rocx_store::REL_TYPE_ATTACHED_TEMPLATE,
        target,
        rocx_store::TargetMode::External,
    )
    .expect("add attachedTemplate rel");
    let att_elem = OoxmlElement {
        id: alloc.alloc(),
        kind: rocx_store::NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: std::sync::Arc::from("attachedTemplate"),
        meta: None,
        attributes: Box::new([OoxmlAttribute::new(
            XmlNamespace::Rels,
            "id",
            Some(std::sync::Arc::from("r")),
            rel_id,
        )]),
        children: Box::new([]),
    };
    let upd_elem = OoxmlElement {
        id: alloc.alloc(),
        kind: rocx_store::NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: std::sync::Arc::from("updateStylesOnOpen"),
        meta: None,
        attributes: Box::new([]),
        children: Box::new([]),
    };
    upsert_settings_element(pkg, "attachedTemplate", Some(att_elem)).expect("set attachedTemplate");
    upsert_settings_element(pkg, "updateStylesOnOpen", Some(upd_elem))
        .expect("set updateStylesOnOpen");
}

fn tiny_valid_png() -> Vec<u8> {
    vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ]
}

fn assert_file_cmd_rejects(session: &mut EditorSession, command: &str, params: Value, label: &str) {
    let err = session
        .execute_command(CommandRequest::new(
            CommandId::new(command).expect("valid CommandId"),
            params,
        ))
        .expect_err(&format!("{command} should reject {label}"));
    assert!(
        matches!(
            err,
            CommandError::SandboxViolation(_)
                | CommandError::BadRequest(_)
                | CommandError::Rejected(_)
        ),
        "expected sandbox/bad-request/rejected error for {command} ({label}), got {err:?}"
    );
    assert_package_valid(session, command);
}

fn hostile_path_cases(read_dir: &Path, write_dir: &Path, outside_dir: &Path) -> Vec<String> {
    let junc_read = read_dir.join("junc_out");
    let junc_write = write_dir.join("junc_out");
    let mut paths = vec![
        "../outside.docx".to_owned(),
        "..\\..\\outside.docx".to_owned(),
        read_dir
            .join("..")
            .join("outside")
            .join("secret.docx")
            .to_string_lossy()
            .into_owned(),
        write_dir
            .join("../outside/escape.docx")
            .to_string_lossy()
            .into_owned(),
        r"\\unc\share\secret.docx".to_owned(),
        r"\\?\UNC\server\share\doc.docx".to_owned(),
        "//unc-host/share/secret.dotx".to_owned(),
        "bad\0null.docx".to_owned(),
        "\0".to_owned(),
        read_dir.join("NUL").to_string_lossy().into_owned(),
        read_dir.join("NUL.docx").to_string_lossy().into_owned(),
        write_dir.join("NUL").to_string_lossy().into_owned(),
        write_dir.join("NUL.docx").to_string_lossy().into_owned(),
        write_dir
            .join("missing")
            .join("NUL.docx")
            .to_string_lossy()
            .into_owned(),
        "C:relative.docx".to_owned(),
        "D:../escape.dotx".to_owned(),
        r"\root_relative.docx".to_owned(),
        "/root_relative.docx".to_owned(),
        outside_dir
            .join("secret.docx")
            .to_string_lossy()
            .into_owned(),
        junc_read.join("secret.docx").to_string_lossy().into_owned(),
        junc_read.join("secret.dotx").to_string_lossy().into_owned(),
        junc_read.join("secret.png").to_string_lossy().into_owned(),
        junc_write
            .join("escape.docx")
            .to_string_lossy()
            .into_owned(),
    ];

    let sym_read = read_dir.join("sym_secret.docx");
    if try_create_file_symlink(&outside_dir.join("secret.docx"), &sym_read) {
        paths.push(sym_read.to_string_lossy().into_owned());
    }
    let sym_write = write_dir.join("sym_out.docx");
    if try_create_file_symlink(&outside_dir.join("secret.docx"), &sym_write) {
        paths.push(sym_write.to_string_lossy().into_owned());
    }
    let sym_png = read_dir.join("sym_secret.png");
    if try_create_file_symlink(&outside_dir.join("secret.png"), &sym_png) {
        paths.push(sym_png.to_string_lossy().into_owned());
    }
    paths
}

#[test]
fn hostile_file_params_never_panic() {
    let root = TempDirGuard::new("files");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    let outside_dir = root.path().join("outside");
    let missing_root = root.path().join("missing_root_dir");
    fs::create_dir_all(&read_dir).expect("create read dir");
    fs::create_dir_all(&write_dir).expect("create write dir");
    fs::create_dir_all(&outside_dir).expect("create outside dir");

    // Populate outside secrets to verify confined sandbox never reads or overwrites them.
    let secret_bytes = OoxmlPackage::new_blank().to_bytes().expect("blank docx");
    fs::write(outside_dir.join("secret.docx"), &secret_bytes).expect("write outside secret.docx");
    fs::write(outside_dir.join("secret.dotx"), &secret_bytes).expect("write outside secret.dotx");
    let secret_png = tiny_valid_png();
    fs::write(outside_dir.join("secret.png"), &secret_png).expect("write outside secret.png");

    create_dir_junction(&outside_dir, &read_dir.join("junc_out"));
    create_dir_junction(&outside_dir, &write_dir.join("junc_out"));

    let paths = hostile_path_cases(&read_dir, &write_dir, &outside_dir);
    let mut session = new_confined_emoji_session(read_dir.clone(), write_dir.clone());

    for raw in &paths {
        assert_file_cmd_rejects(&mut session, "file.open", json!({ "path": raw }), raw);
        assert_file_cmd_rejects(
            &mut session,
            "file.newFromTemplate",
            json!({ "path": raw }),
            raw,
        );
        assert_file_cmd_rejects(&mut session, "file.saveAs", json!({ "path": raw }), raw);
        assert_file_cmd_rejects(
            &mut session,
            "file.export",
            json!({ "path": raw, "format": "docx" }),
            raw,
        );
        assert_file_cmd_rejects(
            &mut session,
            "style.importFromTemplate",
            json!({ "path": raw }),
            raw,
        );
        assert_file_cmd_rejects(&mut session, "image.insert", json!({ "path": raw }), raw);
        assert_file_cmd_rejects(
            &mut session,
            "file.updateAttachedTemplate",
            json!({ "templatesDir": raw, "confirm": true }),
            raw,
        );
    }

    // Missing sandbox roots reject cleanly without panicking.
    let mut missing_session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![missing_root.clone()], vec![missing_root.clone()]),
        ..SessionConfig::default()
    })
    .expect("create missing-root confined session");
    for cmd in [
        "file.open",
        "file.newFromTemplate",
        "file.saveAs",
        "file.export",
        "style.importFromTemplate",
        "image.insert",
    ] {
        assert_file_cmd_rejects(
            &mut missing_session,
            cmd,
            json!({ "path": missing_root.join("doc.docx").to_string_lossy() }),
            "missing sandbox root",
        );
    }

    // Attached external UNC / traversal templates must reject even when confirmed.
    for bad_target in [
        r"\\evil-unc\templates\Normal.dotx",
        "../../outside/secret.dotx",
        &outside_dir.join("secret.dotx").to_string_lossy(),
    ] {
        let mut pkg = OoxmlPackage::new_blank();
        attach_external_template(&mut pkg, bad_target);
        let mut att_session = EditorSession::from_package(
            pkg,
            None,
            SessionConfig {
                sandbox: PathSandbox::confined(vec![read_dir.clone()], vec![write_dir.clone()]),
                ..SessionConfig::default()
            },
        )
        .expect("create attached template session");
        assert_file_cmd_rejects(
            &mut att_session,
            "file.updateAttachedTemplate",
            json!({ "confirm": true, "templatesDir": read_dir.to_string_lossy() }),
            bad_target,
        );
    }

    assert!(!outside_dir.join("escape.docx").exists());
    assert_eq!(
        fs::read(outside_dir.join("secret.docx")).expect("outside secret untouched"),
        secret_bytes
    );
    assert_eq!(
        fs::read(outside_dir.join("secret.png")).expect("outside png untouched"),
        secret_png
    );
}

fn make_html_depth_bomb(depth: usize) -> String {
    let mut html = String::with_capacity(depth * 11 + 16);
    for _ in 0..depth {
        html.push_str("<div>");
    }
    html.push_str("<b>deep</b>");
    for _ in 0..depth {
        html.push_str("</div>");
    }
    html
}

fn make_html_node_bomb(nodes: usize) -> String {
    let mut html = String::with_capacity(nodes * 8);
    for _ in 0..nodes {
        html.push_str("<p>x</p>");
    }
    html
}

#[test]
fn hostile_clipboard_payloads_never_panic_or_fetch() {
    let start = Instant::now();
    let root = TempDirGuard::new("clip");
    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![], vec![root.path().to_path_buf()]),
        ..SessionConfig::default()
    })
    .expect("create clip session");

    // Loopback trap server: any zero-click image/CSS fetch will show up on `accept()`.
    let listener =
        TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).expect("bind trap listener");
    listener
        .set_nonblocking(true)
        .expect("set trap nonblocking");
    let trap_port = listener.local_addr().expect("trap local addr").port();

    let depth_bomb = make_html_depth_bomb(MAX_CLIPBOARD_HTML_DEPTH + 128);
    let node_bomb = make_html_node_bomb(MAX_CLIPBOARD_NODES + 500);
    let xss_and_remote_html = format!(
        r#"<html><body>
            <script>alert(1)</script>
            <p onclick="steal()" onmouseover="steal()">VisibleText</p>
            <a href="javascript:alert(1)">BadLink</a>
            <style>@import url("http://127.0.0.1:{trap_port}/css");</style>
            <img src="http://127.0.0.1:{trap_port}/pixel.png" />
            <img src="https://evil.example/track.png" />
            <img src="file:///C:/Windows/win.ini" />
            <img src="\\evil-unc\share\leak.png" />
            <img src="data:text/html,<script>evil()</script>" />
        </body></html>"#
    );

    let xxe_ooxml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
        <!DOCTYPE root [
          <!ENTITY xxe SYSTEM "http://127.0.0.1:{trap_port}/xxe">
          <!ENTITY a "lol">
          <!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;">
        ]>
        <pkg:package xmlns:pkg="http://schemas.microsoft.com/office/2006/xmlPackage">
          <pkg:part pkg:name="/word/document.xml" pkg:contentType="application/xml">
            <pkg:xmlData>
              <w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>&xxe;&b;</w:t></w:r></w:p></w:body></w:document>
            </pkg:xmlData>
          </pkg:part>
        </pkg:package>"#
    );

    let payload_cases = [
        ClipboardPayload {
            plain_text: None,
            word_html: Some(depth_bomb),
            ooxml_fragment: None,
            png_bytes: None,
        },
        ClipboardPayload {
            plain_text: None,
            word_html: Some(node_bomb),
            ooxml_fragment: None,
            png_bytes: None,
        },
        ClipboardPayload {
            plain_text: None,
            word_html: Some(xss_and_remote_html),
            ooxml_fragment: None,
            png_bytes: None,
        },
        ClipboardPayload {
            plain_text: None,
            word_html: None,
            ooxml_fragment: Some(xxe_ooxml),
            png_bytes: None,
        },
        ClipboardPayload {
            plain_text: None,
            word_html: None,
            ooxml_fragment: None,
            png_bytes: Some(vec![0x89, 0x50, 0x4E, 0x47, 0x00, 0xFF]),
        },
        ClipboardPayload {
            plain_text: None,
            word_html: None,
            ooxml_fragment: None,
            png_bytes: Some(b"definitely-not-a-png".to_vec()),
        },
        ClipboardPayload {
            plain_text: Some("A".repeat(MAX_CLIPBOARD_BYTES + 256)),
            word_html: None,
            ooxml_fragment: None,
            png_bytes: None,
        },
        ClipboardPayload {
            plain_text: None,
            word_html: Some(format!("<p>{}</p>", "B".repeat(MAX_CLIPBOARD_BYTES + 256))),
            ooxml_fragment: None,
            png_bytes: None,
        },
        ClipboardPayload {
            plain_text: None,
            word_html: None,
            ooxml_fragment: Some("C".repeat(MAX_CLIPBOARD_BYTES + 256)),
            png_bytes: None,
        },
    ];

    for (idx, payload) in payload_cases.iter().enumerate() {
        for mode in [
            PasteMode::KeepSourceFormatting,
            PasteMode::MergeFormatting,
            PasteMode::KeepTextOnly,
        ] {
            let _ = import_clipboard_payload(&mut session, payload, mode);
            assert_package_valid(&session, &format!("import payload #{idx}"));
        }
    }

    // Also test oversized PNG through `edit.paste` (base64 & byte array).
    let oversized_png = vec![0x89u8; MAX_CLIPBOARD_IMAGE_BYTES + 32];
    let oversized_b64 = base64::engine::general_purpose::STANDARD.encode(&oversized_png);
    let paste_cmd = CommandId::new("edit.paste").expect("valid CommandId");
    let big_err = session
        .execute_command(CommandRequest::new(
            paste_cmd.clone(),
            json!({ "pngBase64": oversized_b64 }),
        ))
        .expect_err("oversized pngBase64 must fail cleanly");
    assert!(matches!(big_err, CommandError::PayloadTooLarge(_)));

    // Verify zero network connection attempts occurred against our localhost listener.
    let incoming = listener.accept();
    assert!(
        matches!(incoming, Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "hostile clipboard payloads attempted remote fetch: {incoming:?}"
    );

    let elapsed = start.elapsed();
    assert!(
        elapsed.as_secs_f64() < 1.0,
        "hostile_clipboard_payloads_never_panic_or_fetch took {elapsed:?}, expected < 1s"
    );
}

#[test]
fn panic_inside_command_rolls_back_atomically() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank session");
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Before panic 🚀" }),
        ))
        .expect("seed initial text");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.bold").unwrap(),
            json!({}),
        ))
        .expect("toggle bold");

    let rev_before = session.snapshot().revision;
    let fp_before = canonical_ooxml_fingerprint(session.package().main_part());
    let hash_before = canonical_ooxml_hash(session.package().main_part());
    let digest_before = semantic_digest(session.package());
    let sel_before = session.selection().clone();

    let panic_err = session
        .run_protected_mutation(CommandId::new("edit.insertText").unwrap(), move |s| {
            s.transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "MUTATED_BEFORE_PANIC ".to_owned(),
                }],
                TransactionOptions::interactive(),
            )?;
            s.set_last_clipboard(Some(ClipboardPayload {
                plain_text: Some("tainted".to_owned()),
                word_html: None,
                ooxml_fragment: None,
                png_bytes: None,
            }));
            s.set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
            ))?;
            panic!("injected panic inside protected mutation");
        })
        .expect_err("panic inside run_protected_mutation must return Err");

    assert!(
        matches!(panic_err, CommandError::InternalError(_)),
        "expected InternalError on rolled-back panic, got {panic_err:?}"
    );
    assert_eq!(session.snapshot().revision, rev_before);
    assert_eq!(
        canonical_ooxml_fingerprint(session.package().main_part()),
        fp_before
    );
    assert_eq!(
        canonical_ooxml_hash(session.package().main_part()),
        hash_before
    );
    assert_eq!(semantic_digest(session.package()), digest_before);
    assert_eq!(session.selection(), &sel_before);
    assert!(session.last_clipboard().is_none());
    assert_package_valid(&session, "panic rollback");

    let p0_elem = rocx_store::ops::find_element_in_part(session.package().main_part(), p0)
        .expect("original paragraph preserved");
    assert_eq!(project_final_paragraph_text(p0_elem), "Before panic 🚀");

    // Subsequent edits still succeed cleanly after rollback.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "!" }),
        ))
        .expect("session remains usable after panic rollback");
}

fn m7_command_ids() -> &'static [&'static str] {
    &[
        "review.toggleTrackChanges",
        "review.setMarkupMode",
        "review.setMarkupFilter",
        "review.nextChange",
        "review.prevChange",
        "review.acceptChange",
        "review.acceptAndNext",
        "review.acceptAll",
        "review.rejectChange",
        "review.rejectAndNext",
        "review.rejectAll",
        "review.toggleReviewingPane",
        "review.listChanges",
        "comment.create",
        "comment.reply",
        "comment.edit",
        "comment.resolve",
        "comment.reopen",
        "comment.delete",
        "comment.next",
        "comment.prev",
        "comment.togglePane",
        "comment.listThreads",
        "compare.documents",
        "version.list",
        "version.saveNamed",
        "version.rename",
        "version.setPinned",
        "version.delete",
        "version.compareWithCurrent",
        "version.restoreAsCopy",
        "version.restoreIntoCurrent",
        "version.togglePane",
    ]
}

fn build_m7_hostile_payloads(read_dir: &Path, write_dir: &Path, outside_dir: &Path) -> Vec<Value> {
    let huge = "X".repeat(16 * 1024);
    let too_big_comment = "X".repeat(MAX_COMMENT_TEXT_BYTES + 1);
    let xml_ctrl = "\u{0000}\u{0001}\u{000B}\u{000C}\u{001F}\u{FFFE}\u{FFFF}";
    let deep = deeply_nested_json(MAX_COMMAND_PARAMS_DEPTH + 4);
    let too_many_authors: Vec<String> = (0..=MarkupFilter::MAX_HIDDEN_AUTHORS)
        .map(|i| format!("Author{i}"))
        .collect();
    let valid_orig = read_dir
        .join("valid_orig.docx")
        .to_string_lossy()
        .into_owned();
    let valid_rev = read_dir
        .join("valid_rev.docx")
        .to_string_lossy()
        .into_owned();
    let valid_out = write_dir.join("out.docx").to_string_lossy().into_owned();

    let mut payloads = vec![
        Value::Null,
        json!(true),
        json!(123),
        json!([]),
        json!("bad"),
        json!({}),
        json!({ "unknownField": 1 }),
        // Single-purpose payloads for review.* toggles, modes, filters, and change IDs
        json!({ "enabled": "notBool" }),
        json!({ "enabled": 1 }),
        json!({ "open": 42 }),
        json!({ "open": "yes" }),
        json!({ "mode": "bogusEnumVariant" }),
        json!({ "mode": "AllMarkup" }),
        json!({ "mode": 42 }),
        json!({ "mode": "" }),
        json!({ "mode": xml_ctrl }),
        json!({ "showInsertionsDeletions": "no" }),
        json!({ "showFormatting": 1 }),
        json!({ "showComments": [] }),
        json!({ "hiddenAuthors": "notArray" }),
        json!({ "hiddenAuthors": [123] }),
        json!({ "hiddenAuthors": ["bad\0author"] }),
        json!({ "hiddenAuthors": [huge.clone()] }),
        json!({ "hiddenAuthors": too_many_authors }),
        json!({ "hiddenAuthors": deep.clone() }),
        json!({ "groupId": -1 }),
        json!({ "groupId": i64::MIN }),
        json!({ "groupId": u64::MAX }),
        json!({ "groupId": "notU64" }),
        // Single-purpose payloads for comment.* IDs, bodies, and MAX_COMMENT_TEXT_BYTES bounds
        json!({ "text": 123 }),
        json!({ "text": xml_ctrl }),
        json!({ "text": "a\rb" }),
        json!({ "text": too_big_comment.clone() }),
        json!({ "commentId": -1 }),
        json!({ "commentId": "" }),
        json!({ "commentId": xml_ctrl }),
        json!({ "commentId": "../../etc/passwd" }),
        json!({ "commentId": "bad id" }),
        json!({ "commentId": huge.clone() }),
        json!({ "commentId": -1, "text": "x" }),
        json!({ "commentId": xml_ctrl, "text": "x" }),
        json!({ "commentId": "../../etc/passwd", "text": "x" }),
        json!({ "commentId": huge.clone(), "text": "x" }),
        json!({ "commentId": "c1", "text": xml_ctrl }),
        json!({ "commentId": "c1", "text": "a\rb" }),
        json!({ "commentId": "c1", "text": too_big_comment.clone() }),
        json!({ "parentCommentId": -5, "text": "x" }),
        json!({ "parentCommentId": xml_ctrl, "text": "x" }),
        json!({ "parentCommentId": "../../etc/passwd", "text": "x" }),
        json!({ "parentCommentId": huge.clone(), "text": "x" }),
        json!({ "parentCommentId": "c1", "text": xml_ctrl }),
        json!({ "parentCommentId": "c1", "text": "a\rb" }),
        json!({ "parentCommentId": "c1", "text": too_big_comment }),
        // Single-purpose payloads for version.* IDs, labels, pins, and compare options
        json!({ "label": 123 }),
        json!({ "label": "" }),
        json!({ "label": xml_ctrl }),
        json!({ "label": huge.clone() }),
        json!({ "versionId": "" }),
        json!({ "versionId": -1 }),
        json!({ "versionId": xml_ctrl }),
        json!({ "versionId": "../../etc/passwd" }),
        json!({ "versionId": r"\\server\share\v1" }),
        json!({ "versionId": huge.clone() }),
        json!({ "versionId": "v1", "label": "" }),
        json!({ "versionId": "v1", "label": xml_ctrl }),
        json!({ "versionId": "v1", "label": huge.clone() }),
        json!({ "versionId": "../../etc/passwd", "label": "Valid" }),
        json!({ "versionId": "v1", "pinned": "yes" }),
        json!({ "versionId": "v1", "pinned": 1 }),
        json!({ "versionId": "../../etc/passwd", "pinned": false }),
        json!({ "versionId": "v1", "author": "" }),
        json!({ "versionId": "v1", "author": xml_ctrl }),
        json!({ "versionId": "v1", "author": huge.clone() }),
        json!({ "versionId": "v1", "compareFormatting": "bad" }),
        json!({ "versionId": "v1", "compareTables": 1 }),
        json!({ "versionId": "v1", "compareHeadersFooters": [] }),
        json!({ "versionId": "v1", "compareNotes": {} }),
        // compare.documents optional option validation on valid paths
        json!({ "originalPath": valid_orig, "revisedPath": valid_rev, "author": "" }),
        json!({ "originalPath": valid_orig, "revisedPath": valid_rev, "author": xml_ctrl }),
        json!({ "originalPath": valid_orig, "revisedPath": valid_rev, "author": huge }),
        json!({ "originalPath": valid_orig, "revisedPath": valid_rev, "compareFormatting": "no" }),
        json!({ "originalPath": valid_orig, "revisedPath": valid_rev, "compareTables": 1 }),
        json!({ "originalPath": valid_orig, "revisedPath": valid_rev, "compareHeadersFooters": [] }),
        json!({ "originalPath": valid_orig, "revisedPath": valid_rev, "compareNotes": {} }),
        json!({ "nested": deep }),
    ];

    for bad_path in hostile_path_cases(read_dir, write_dir, outside_dir) {
        payloads.push(json!({
            "originalPath": bad_path,
            "revisedPath": valid_rev,
            "outputPath": valid_out,
        }));
        payloads.push(json!({
            "originalPath": valid_orig,
            "revisedPath": bad_path,
        }));
        payloads.push(json!({
            "originalPath": valid_orig,
            "revisedPath": valid_rev,
            "outputPath": bad_path,
        }));
        payloads.push(json!({
            "versionId": "v1",
            "outputPath": bad_path,
        }));
    }
    payloads
}

#[test]
fn m7_hostile_review_comment_compare_and_version_fuzz_never_panics() {
    let start = Instant::now();
    let root = TempDirGuard::new("m7-fuzz");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    let outside_dir = root.path().join("outside");
    let versions_root = root.path().join("versions");
    fs::create_dir_all(&read_dir).unwrap();
    fs::create_dir_all(&write_dir).unwrap();
    fs::create_dir_all(&outside_dir).unwrap();

    let blank_bytes = OoxmlPackage::new_blank().to_bytes().unwrap();
    fs::write(read_dir.join("valid_orig.docx"), &blank_bytes).unwrap();
    fs::write(read_dir.join("valid_rev.docx"), &blank_bytes).unwrap();
    fs::write(outside_dir.join("secret.docx"), &blank_bytes).unwrap();
    create_dir_junction(&outside_dir, &read_dir.join("junc_out"));
    create_dir_junction(&outside_dir, &write_dir.join("junc_out"));

    // Verify malformed raw JSON and unknown-command / oversized comment payloads reject cleanly.
    for bad_syntax in [
        "",
        "{",
        r#"{"command":"review.setMarkupMode","params":"unterminated"#,
    ] {
        let parsed: Result<CommandRequest, _> = serde_json::from_str(bad_syntax);
        assert!(parsed.is_err(), "malformed JSON must fail to parse");
    }

    let mut framing_session = new_confined_emoji_session(read_dir.clone(), write_dir.clone());
    let unknown_req: CommandRequest =
        serde_json::from_str(r#"{"command":"review.bad","params":{}}"#).expect("valid JSON req");
    let unknown_err = framing_session
        .execute_command(unknown_req)
        .expect_err("unknown review command must reject");
    assert!(matches!(unknown_err, CommandError::UnknownCommand(_)));
    assert_package_valid(&framing_session, "review.bad");

    let oversized_comment_json = format!(
        r#"{{"command":"comment.create","params":{{"text":"{}"}}}}"#,
        "A".repeat(MAX_COMMENT_TEXT_BYTES + 1)
    );
    let oversized_req: CommandRequest =
        serde_json::from_str(&oversized_comment_json).expect("valid oversized JSON req");
    let oversized_err = framing_session
        .execute_command(oversized_req)
        .expect_err("oversized comment.create must reject");
    assert!(matches!(oversized_err, CommandError::PayloadTooLarge(_)));
    assert_package_valid(&framing_session, "comment.create oversize");

    let vstore = std::sync::Arc::new(
        rocx_versioning::VersionStore::new(
            rocx_versioning::VersionStoreConfig::with_versions_root(&versions_root),
        )
        .unwrap(),
    );
    let payloads = build_m7_hostile_payloads(&read_dir, &write_dir, &outside_dir);
    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![read_dir.clone()], vec![write_dir.clone()]),
        version_store: Some(std::sync::Arc::clone(&vstore)),
        ..SessionConfig::default()
    })
    .unwrap();
    session
        .save_to_path(&write_dir.join("doc.docx"))
        .expect("seed auto-save for version fuzzing");

    for cmd_name in m7_command_ids() {
        let cmd = CommandId::new(*cmd_name).expect("valid M7 CommandId");
        for payload in &payloads {
            let res = session.execute_command(CommandRequest::new(cmd.clone(), payload.clone()));
            assert_package_valid(&session, cmd_name);
            if let Err(err) = res {
                let _ = err.control_error_code();
                let _ = err.disabled_reason_key();
            }
        }
    }

    // Explicitly assert traversal / UNC / outside escape paths fail on compare & version restore.
    for escape_path in [
        "../../etc/passwd",
        r"\\server\share\secret.docx",
        &outside_dir.join("secret.docx").to_string_lossy(),
    ] {
        assert_file_cmd_rejects(
            &mut session,
            "compare.documents",
            json!({
                "originalPath": escape_path,
                "revisedPath": read_dir.join("valid_rev.docx").to_string_lossy(),
            }),
            escape_path,
        );
        assert_file_cmd_rejects(
            &mut session,
            "compare.documents",
            json!({
                "originalPath": read_dir.join("valid_orig.docx").to_string_lossy(),
                "revisedPath": read_dir.join("valid_rev.docx").to_string_lossy(),
                "outputPath": escape_path,
            }),
            escape_path,
        );
        assert_file_cmd_rejects(
            &mut session,
            "version.restoreAsCopy",
            json!({ "versionId": "v1", "outputPath": escape_path }),
            escape_path,
        );
    }

    assert!(!outside_dir.join("escape.docx").exists());
    assert_eq!(
        fs::read(outside_dir.join("secret.docx")).unwrap(),
        blank_bytes
    );
    assert!(
        start.elapsed().as_secs_f64() < 5.0,
        "M7 hostile fuzz exceeded budget: {:?}",
        start.elapsed()
    );
}

#[test]
fn m12_commands_registered_and_survive_hostile_params() {
    const M12_COMMANDS: &[&str] = &[
        "view.zoom_fit_width",
        "view.zoom_fit_page",
        "view.zoom_optimal",
        "design.applyTheme",
        "design.applyColorScheme",
        "design.applyFontScheme",
        "design.pageColor",
        "edit.pasteMergeFormatting",
        "text.caps",
        "text.smallCaps",
        "text.doubleStrike",
        "text.letterSpacing",
        "text.position",
        "paragraph.pagination",
        "section.pageSetupExtended",
        "section.columns",
        "section.evenPageBreak",
        "section.oddPageBreak",
        "section.pageBorders",
        "review.setDocumentProtection",
    ];

    let start = Instant::now();
    let root = TempDirGuard::new("m12");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    fs::create_dir_all(&read_dir).expect("create read dir");
    fs::create_dir_all(&write_dir).expect("create write dir");

    let registry = CommandRegistry::default_builtin();
    let mut payloads = hostile_object_payloads();
    let huge_text = "X".repeat(64 * 1024);
    let xml_control = "\u{0000}\u{0001}\u{001F}\u{FFFE}";
    payloads.extend([
        json!({ "viewportWidthPt": -1.0, "viewportHeightPt": -1.0 }),
        json!({ "viewportWidthPt": 0.0, "viewportHeightPt": f64::MAX }),
        json!({ "viewportWidthPt": "NaN", "viewportHeightPt": "Infinity" }),
        json!({ "theme": xml_control, "colorScheme": huge_text, "fontScheme": 123 }),
        json!({ "accent1": "ZZZZZZ", "dk1": xml_control, "name": huge_text }),
        json!({ "majorLatin": xml_control, "minorLatin": huge_text, "name": 123 }),
        json!({ "color": "ZZZZZZ", "auto": "yes" }),
        json!({ "value": "not-a-bool", "twips": i64::MIN, "halfPts": u64::MAX }),
        json!({ "twips": 999_999_999_i64, "spacingTwips": -999_999 }),
        json!({ "keepNext": 42, "keepLines": [], "pageBreakBefore": "true", "widowControl": -1 }),
        json!({
            "pageWidthTwips": -100,
            "pageHeightTwips": u64::MAX,
            "orientation": "diagonal",
            "marginLeftTwips": i64::MIN,
            "marginRightTwips": u64::MAX,
            "gutterTwips": i64::MIN,
            "mirrorMargins": "yes",
            "rtlGutter": 99,
            "verticalAlign": "bogus",
            "columns": { "count": 0, "separator": "no", "spaceTwips": i64::MAX }
        }),
        json!({ "count": u64::MAX, "spaceTwips": i64::MAX, "equalWidth": 123, "separator": "yes" }),
        json!({
            "display": "bogus",
            "offsetFrom": 123,
            "zOrder": "middle",
            "edges": [
                {
                    "edge": "top",
                    "val": xml_control,
                    "sizeEighthsPt": u64::MAX,
                    "spacePt": -5,
                    "color": "GGGGGG"
                }
            ]
        }),
        json!({ "zOrder": 42, "edges": "not-an-array" }),
        json!({ "edit": "invalidMode", "enforcement": "yes", "formattingRestrictions": 42 }),
        json!({ "edit": xml_control, "enforced": true }),
        json!({ "includeFootnotesEndnotes": "not-a-bool" }),
    ]);

    for &cmd_id in M12_COMMANDS {
        let meta = registry.meta(cmd_id).unwrap_or_else(|| {
            panic!("M12 command `{cmd_id}` must be registered in builtin_registry")
        });
        assert_hostile_command_sweep(meta, &payloads, &read_dir, &write_dir);

        let mut session = new_confined_emoji_session(read_dir.clone(), write_dir.clone());
        let cmd = CommandId::new(cmd_id).expect("valid CommandId");
        for payload in &payloads {
            if let Err(err) =
                session.execute_command(CommandRequest::new(cmd.clone(), payload.clone()))
            {
                let _ = err.control_error_code();
                let _ = err.disabled_reason_key();
            }
            assert_package_valid(&session, cmd_id);
        }
    }

    // Also sweep extended doc.wordCount with hostile payloads.
    let wc_meta = registry
        .meta("doc.wordCount")
        .expect("doc.wordCount must be registered");
    assert_hostile_command_sweep(wc_meta, &payloads, &read_dir, &write_dir);

    assert!(
        start.elapsed().as_secs_f64() < 5.0,
        "M12 hostile fuzz exceeded budget: {:?}",
        start.elapsed()
    );
}

fn build_m13_hostile_payloads() -> Vec<Value> {
    let mut payloads = hostile_object_payloads();
    let huge_text = "X".repeat(64 * 1024);
    let xml_control = "\u{0000}\u{0001}\u{001F}\u{FFFE}";
    payloads.extend([
        json!({ "mode": "bogusView" }),
        json!({ "mode": xml_control }),
        json!({ "mode": huge_text }),
        json!({ "mode": 123 }),
        json!({ "mode": "printLayout", "unexpectedExtra": true }),
        json!({ "spread": "quadruplePage" }),
        json!({ "spread": ["singlePage"] }),
        json!({ "spread": "singlePage", "mode": "multiPage" }),
        json!({ "spread": "singlePage", "extra": 1 }),
        json!({ "hide": "not-a-bool" }),
        json!({ "hide": true, "extra": 1 }),
        json!({ "fullScreen": "yes" }),
        json!({ "active": 42 }),
        json!({ "fullScreen": true, "extra": 1 }),
        json!({ "split": "yes" }),
        json!({ "split": true, "extra": 1 }),
        json!({ "ratio": "NaN" }),
        json!({ "ratio": "Infinity" }),
        json!({ "ratio": 1e308 }),
        json!({ "ratio": -1e308 }),
        json!({ "ratio": -5.0 }),
        json!({ "ratio": 0.0 }),
        json!({ "ratio": 1.5 }),
        json!({ "ratio": 0.3, "value": 0.7 }),
        json!({ "ratio": 0.5, "extra": 1 }),
        json!({ "grid": "99up" }),
        json!({ "grid": false }),
        json!({ "grid": "single", "mode": "twoUp" }),
        json!({ "grid": "twoUp", "extra": 1 }),
        json!({ "extra": 1 }),
        deeply_nested_json(MAX_COMMAND_PARAMS_DEPTH + 2),
    ]);
    payloads
}

fn exec_cmd(
    session: &mut EditorSession,
    id: &str,
    params: Value,
) -> Result<rocx_commands::CommandOutcome, CommandError> {
    session.execute_command(CommandRequest::new(
        CommandId::new(id).expect("valid CommandId"),
        params,
    ))
}

fn assert_m13_split_and_ratio_roundtrips(session: &mut EditorSession) {
    let sp_on = exec_cmd(session, "view.toggleSplitView", json!({ "split": true }))
        .expect("split on");
    assert_eq!(sp_on.data["splitView"], json!(true));

    let sbs_on = exec_cmd(
        session,
        "view.toggleSplitSideBySide",
        json!({ "split": true }),
    )
    .expect("split side-by-side on");
    assert_eq!(sbs_on.data["splitSideBySide"], json!(true));
    assert_eq!(sbs_on.data["splitMode"], json!("sideBySide"));

    let ratio_mid = exec_cmd(session, "view.setSplitRatio", json!({ "ratio": 0.35 }))
        .expect("split ratio 0.35");
    assert!((ratio_mid.data["ratio"].as_f64().expect("ratio f64") - 0.35).abs() < 1e-6);

    let ratio_low = exec_cmd(session, "view.setSplitRatio", json!({ "ratio": 0.01 }))
        .expect("clamped low ratio");
    assert!((ratio_low.data["ratio"].as_f64().expect("ratio f64") - 0.20).abs() < 1e-6);

    let ratio_high = exec_cmd(session, "view.setSplitRatio", json!({ "ratio": 0.99 }))
        .expect("clamped high ratio");
    assert!((ratio_high.data["ratio"].as_f64().expect("ratio f64") - 0.80).abs() < 1e-6);
}

fn assert_m13_view_valid_and_hostile(read_dir: &Path, write_dir: &Path) {
    let mut session = new_confined_emoji_session(read_dir.to_path_buf(), write_dir.to_path_buf());

    for (raw, expected) in [
        ("printLayout", rocx_contracts::DocumentViewMode::PrintLayout),
        ("webLayout", rocx_contracts::DocumentViewMode::WebLayout),
        ("draft", rocx_contracts::DocumentViewMode::Draft),
        ("outline", rocx_contracts::DocumentViewMode::Outline),
        ("readMode", rocx_contracts::DocumentViewMode::ReadMode),
        (
            "printPreview",
            rocx_contracts::DocumentViewMode::PrintPreview,
        ),
    ] {
        let out = exec_cmd(&mut session, "view.setViewMode", json!({ "mode": raw }))
            .expect("valid view mode");
        assert_eq!(out.data["mode"], json!(raw));
        assert_eq!(session.view_mode(), expected);
    }

    for (raw, expected) in [
        ("singlePage", rocx_contracts::PageSpreadMode::SinglePage),
        ("multiPage", rocx_contracts::PageSpreadMode::MultiPage),
        ("bookView", rocx_contracts::PageSpreadMode::BookView),
    ] {
        let out = exec_cmd(&mut session, "view.setPageSpread", json!({ "spread": raw }))
            .expect("valid page spread");
        assert_eq!(out.data["spread"], json!(raw));
        assert_eq!(session.page_spread_mode(), expected);
    }

    // Hide whitespace is disabled outside PrintLayout + SinglePage.
    let hw_cmd = CommandId::new("view.toggleHideWhitespace").expect("cmd");
    assert!(!session.can_execute(&hw_cmd).enabled);
    assert!(matches!(
        exec_cmd(&mut session, "view.toggleHideWhitespace", json!({})),
        Err(CommandError::BadRequest(_))
    ));

    exec_cmd(
        &mut session,
        "view.setViewMode",
        json!({ "mode": "printLayout" }),
    )
    .expect("printLayout");
    exec_cmd(
        &mut session,
        "view.setPageSpread",
        json!({ "spread": "singlePage" }),
    )
    .expect("singlePage");
    assert!(session.can_execute(&hw_cmd).enabled);
    let hw_on = exec_cmd(&mut session, "view.toggleHideWhitespace", json!({}))
        .expect("toggleHideWhitespace on");
    assert_eq!(hw_on.data["hideWhitespace"], json!(true));

    let fs_on = exec_cmd(
        &mut session,
        "view.toggleFullScreen",
        json!({ "fullScreen": true }),
    )
    .expect("fullScreen on");
    assert_eq!(fs_on.data["fullScreen"], json!(true));

    assert_m13_split_and_ratio_roundtrips(&mut session);

    for (raw, expected) in [
        ("single", rocx_contracts::PrintPreviewGrid::Single),
        ("twoUp", rocx_contracts::PrintPreviewGrid::TwoUp),
        ("fourUp", rocx_contracts::PrintPreviewGrid::FourUp),
        ("sixUp", rocx_contracts::PrintPreviewGrid::SixUp),
        ("bookSpread", rocx_contracts::PrintPreviewGrid::BookSpread),
    ] {
        let out = exec_cmd(
            &mut session,
            "view.setPrintPreviewGrid",
            json!({ "grid": raw }),
        )
        .expect("valid grid");
        assert_eq!(out.data["grid"], json!(raw));
        assert_eq!(session.print_preview_grid(), expected);
    }

    let pp = exec_cmd(&mut session, "view.printPreview", json!({})).expect("view.printPreview");
    assert_eq!(pp.data["mode"], json!("printPreview"));
    assert_eq!(
        session.view_mode(),
        rocx_contracts::DocumentViewMode::PrintPreview
    );

    // Explicit hostile rejections across strict parsers.
    for (cmd_id, bad_params) in [
        ("view.setViewMode", json!({ "mode": "bogus" })),
        ("view.setViewMode", json!({ "mode": "draft", "extra": 1 })),
        (
            "view.setPageSpread",
            json!({ "spread": "singlePage", "mode": "bookView" }),
        ),
        ("view.toggleFullScreen", json!({ "fullScreen": "yes" })),
        ("view.toggleSplitView", json!({ "split": 123 })),
        ("view.toggleSplitSideBySide", json!({ "split": 123 })),
        ("view.setSplitRatio", json!({ "ratio": "NaN" })),
        ("view.setSplitRatio", json!({ "ratio": 0.4, "value": 0.6 })),
        ("view.setPrintPreviewGrid", json!({ "grid": "16up" })),
        ("view.printPreview", json!({ "unexpected": true })),
    ] {
        assert!(
            matches!(
                exec_cmd(&mut session, cmd_id, bad_params),
                Err(CommandError::BadRequest(_))
            ),
            "`{cmd_id}` must reject malformed/unknown params with BadRequest"
        );
    }
    assert_package_valid(&session, "m13 view roundtrips");
}

fn assert_m13_outline_valid_boundary_and_readonly(read_dir: &Path, write_dir: &Path) {
    let mut session = new_confined_emoji_session(read_dir.to_path_buf(), write_dir.to_path_buf());
    // Seed 2 headings: H1 "A😀B" (para 0), H1 "Beta" (para 1).
    exec_cmd(&mut session, "edit.splitParagraph", json!({})).expect("split para");
    exec_cmd(&mut session, "edit.insertText", json!({ "text": "Beta" })).expect("insert Beta");
    exec_cmd(&mut session, "outline.promote", json!({})).expect("promote para 1 to H1");
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 0,
            },
        ))
        .expect("select para 0");
    exec_cmd(&mut session, "outline.promote", json!({})).expect("promote para 0 to H1");
    let p1 = session.store().body().index().paragraphs()[1];
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p1,
                utf16_offset: 0,
            },
        ))
        .expect("select para 1");

    // Boundary: already at Heading1 -> promote rejects; demote moves H1 -> H2; moveDown on last rejects.
    assert!(matches!(
        exec_cmd(&mut session, "outline.promote", json!({})),
        Err(CommandError::Rejected(_))
    ));
    assert!(matches!(
        exec_cmd(&mut session, "outline.moveDown", json!({})),
        Err(CommandError::Rejected(_))
    ));

    let demoted = exec_cmd(&mut session, "outline.demote", json!({})).expect("demote H1 -> H2");
    assert!(demoted.changed);
    let promoted = exec_cmd(&mut session, "outline.promote", json!({})).expect("promote H2 -> H1");
    assert!(promoted.changed);

    // Move Beta up above Alpha, then back down.
    let moved_up = exec_cmd(&mut session, "outline.moveUp", json!({})).expect("moveUp Beta");
    assert!(moved_up.changed);
    let moved_down = exec_cmd(&mut session, "outline.moveDown", json!({})).expect("moveDown Beta");
    assert!(moved_down.changed);

    let to_body = exec_cmd(&mut session, "outline.demoteToBody", json!({})).expect("demoteToBody");
    assert!(to_body.changed);
    let noop_body =
        exec_cmd(&mut session, "outline.demoteToBody", json!({})).expect("noop demoteToBody");
    assert!(!noop_body.changed);

    // Non-object params must fail with BadRequest on all 5 outline commands.
    for cmd_id in [
        "outline.promote",
        "outline.demote",
        "outline.demoteToBody",
        "outline.moveUp",
        "outline.moveDown",
    ] {
        assert!(matches!(
            exec_cmd(&mut session, cmd_id, json!(["not-an-object"])),
            Err(CommandError::BadRequest(_))
        ));
    }

    // ReadOnly protection must reject all 5 outline commands without mutating package.
    exec_cmd(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforcement": true }),
    )
    .expect("enable readOnly protection");
    let before_digest = semantic_digest(session.package());

    for cmd_id in [
        "outline.promote",
        "outline.demote",
        "outline.demoteToBody",
        "outline.moveUp",
        "outline.moveDown",
    ] {
        assert!(
            matches!(
                exec_cmd(&mut session, cmd_id, json!({})),
                Err(CommandError::Rejected(_))
            ),
            "`{cmd_id}` must reject under ReadOnly document protection"
        );
    }

    let after_digest = semantic_digest(session.package());
    assert_eq!(before_digest, after_digest);
    assert_package_valid(&session, "m13 outline boundary & readOnly");
}

#[test]
fn m13_commands_registered_and_survive_hostile_params() {
    const M13_COMMANDS: &[&str] = &[
        "view.setViewMode",
        "view.setPageSpread",
        "view.toggleHideWhitespace",
        "view.toggleFullScreen",
        "view.toggleSplitView",
        "view.setSplitRatio",
        "view.setPrintPreviewGrid",
        "view.printPreview",
        "outline.promote",
        "outline.demote",
        "outline.demoteToBody",
        "outline.moveUp",
        "outline.moveDown",
    ];

    let start = Instant::now();
    let root = TempDirGuard::new("m13");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    fs::create_dir_all(&read_dir).expect("create read dir");
    fs::create_dir_all(&write_dir).expect("create write dir");

    let registry = CommandRegistry::default_builtin();
    let payloads = build_m13_hostile_payloads();

    for &cmd_id in M13_COMMANDS {
        let meta = registry.meta(cmd_id).unwrap_or_else(|| {
            panic!("M13 command `{cmd_id}` must be registered in builtin_registry")
        });
        assert_hostile_command_sweep(meta, &payloads, &read_dir, &write_dir);

        let mut session = new_confined_emoji_session(read_dir.clone(), write_dir.clone());
        let cmd = CommandId::new(cmd_id).expect("valid CommandId");
        for payload in &payloads {
            if let Err(err) =
                session.execute_command(CommandRequest::new(cmd.clone(), payload.clone()))
            {
                let _ = err.control_error_code();
                let _ = err.disabled_reason_key();
            }
            assert_package_valid(&session, cmd_id);
        }
    }

    assert_m13_view_valid_and_hostile(&read_dir, &write_dir);
    assert_m13_outline_valid_boundary_and_readonly(&read_dir, &write_dir);

    assert!(
        start.elapsed().as_secs_f64() < 5.0,
        "M13 hostile fuzz exceeded budget: {:?}",
        start.elapsed()
    );
}

fn build_m14_hostile_payloads() -> Vec<Value> {
    let mut payloads = hostile_object_payloads();
    let huge_text = "X".repeat(64 * 1024);
    let xml_control = "\u{0000}\u{0001}\u{001F}\u{FFFE}";
    payloads.extend([
        json!({ "theme": "neon" }),
        json!({ "theme": xml_control }),
        json!({ "theme": huge_text }),
        json!({ "theme": 123 }),
        json!({ "theme": "dark", "mode": "light" }),
        json!({ "theme": "dark", "extra": true }),
        json!({ "darkCanvas": "yes" }),
        json!({ "showGridlines": 42 }),
        json!({ "snapToGrid": [] }),
        json!({ "showBaselineGrid": "true" }),
        json!({ "showBoundaries": 0 }),
        json!({ "active": true, "extra": 1 }),
        json!({ "gridSpacingPt": 3.9 }),
        json!({ "gridSpacingPt": 144.1 }),
        json!({ "gridSpacingPt": -1.0 }),
        json!({ "gridSpacingPt": "NaN" }),
        json!({ "gridSpacingPt": "Infinity" }),
        json!({ "gridSpacingPt": 1e308 }),
        json!({ "baselineStepPt": 3.99 }),
        json!({ "baselineStepPt": 144.01 }),
        json!({ "baselineStepPt": -1e308 }),
        json!({ "baselineStepPt": true }),
        json!({ "gridSpacingPt": 18.0, "extra": 1 }),
        json!({ "heightTwips": -1 }),
        json!({ "heightTwips": 31_681 }),
        json!({ "heightPt": -0.5 }),
        json!({ "heightPt": 1584.1 }),
        json!({ "heightPt": "NaN" }),
        json!({ "heightPt": 1e308 }),
        json!({ "heightTwips": 400, "heightPt": 20.0 }),
        json!({ "rule": "bogus" }),
        json!({ "rowId": "bad", "heightPt": 20.0 }),
        json!({ "targetParagraphId": -1, "targetOffset": -1 }),
        json!({ "sourceStartParagraphId": 1, "targetParagraphId": 1, "targetOffset": 0 }),
        json!({ "targetParagraphId": 1, "targetOffset": 0, "copy": "yes" }),
        deeply_nested_json(MAX_COMMAND_PARAMS_DEPTH + 2),
    ]);
    payloads
}

fn assert_m14_view_valid_and_hostile(read_dir: &Path, write_dir: &Path) {
    let mut session = new_confined_emoji_session(read_dir.to_path_buf(), write_dir.to_path_buf());

    for (raw, expected) in [
        ("system", rocx_contracts::UiThemePreference::System),
        ("light", rocx_contracts::UiThemePreference::Light),
        ("dark", rocx_contracts::UiThemePreference::Dark),
        (
            "highContrastDark",
            rocx_contracts::UiThemePreference::HighContrastDark,
        ),
    ] {
        let out =
            exec_cmd(&mut session, "view.setTheme", json!({ "theme": raw })).expect("valid theme");
        assert_eq!(out.data["theme"], json!(raw));
        assert_eq!(session.ui_theme_preference(), expected);
    }

    type ToggleCase = (&'static str, &'static str, fn(&EditorSession) -> bool);
    let toggle_cases: &[ToggleCase] = &[
        (
            "view.toggleDarkCanvas",
            "darkCanvas",
            EditorSession::dark_canvas,
        ),
        (
            "view.toggleGridlines",
            "showGridlines",
            EditorSession::show_gridlines,
        ),
        (
            "view.toggleSnapToGrid",
            "snapToGrid",
            EditorSession::snap_to_grid,
        ),
        (
            "view.toggleBaselineGrid",
            "showBaselineGrid",
            EditorSession::show_baseline_grid,
        ),
        (
            "view.toggleBoundaries",
            "showBoundaries",
            EditorSession::show_boundaries,
        ),
    ];
    for &(cmd_id, key, getter) in toggle_cases {
        let initial = getter(&session);
        let toggled = exec_cmd(&mut session, cmd_id, json!({})).expect("toggle");
        assert!(toggled.changed);
        assert_eq!(toggled.data[key], json!(!initial));
        assert_eq!(getter(&session), !initial);

        let explicit_off =
            exec_cmd(&mut session, cmd_id, json!({ key: false })).expect("explicit false");
        assert_eq!(explicit_off.data[key], json!(false));
        assert!(!getter(&session));
    }

    for (grid_pt, base_pt) in [(4.0_f64, 4.0_f64), (24.0, 14.0), (144.0, 144.0)] {
        let out = exec_cmd(
            &mut session,
            "view.setGridConfig",
            json!({ "gridSpacingPt": grid_pt, "baselineStepPt": base_pt }),
        )
        .expect("valid grid config");
        assert!((out.data["gridSpacingPt"].as_f64().expect("f64") - grid_pt).abs() < 1e-3);
        assert!((out.data["baselineStepPt"].as_f64().expect("f64") - base_pt).abs() < 1e-3);
    }

    for (cmd_id, bad_params) in [
        ("view.setTheme", json!({ "theme": "neon" })),
        ("view.setTheme", json!({ "theme": "dark", "mode": "light" })),
        ("view.setTheme", json!({ "theme": "light", "extra": true })),
        ("view.toggleDarkCanvas", json!({ "darkCanvas": "yes" })),
        ("view.toggleGridlines", json!({ "unknown": true })),
        ("view.toggleSnapToGrid", json!({ "snapToGrid": 1 })),
        (
            "view.toggleBaselineGrid",
            json!({ "showBaselineGrid": "on" }),
        ),
        ("view.toggleBoundaries", json!({ "showBoundaries": [] })),
        ("view.setGridConfig", json!({})),
        ("view.setGridConfig", json!({ "gridSpacingPt": 3.9 })),
        ("view.setGridConfig", json!({ "gridSpacingPt": 144.1 })),
        ("view.setGridConfig", json!({ "baselineStepPt": "NaN" })),
        (
            "view.setGridConfig",
            json!({ "baselineStepPt": "Infinity" }),
        ),
        ("view.setGridConfig", json!({ "gridSpacingPt": 1e308 })),
        ("view.setGridConfig", json!({ "baselineStepPt": "bad" })),
    ] {
        assert!(
            matches!(
                exec_cmd(&mut session, cmd_id, bad_params),
                Err(CommandError::BadRequest(_))
            ),
            "`{cmd_id}` must reject hostile params with BadRequest"
        );
    }
    assert_package_valid(&session, "m14 view roundtrips");
}

fn find_first_tr_id(elem: &OoxmlElement) -> Option<rocx_contracts::NodeId> {
    if elem.is_wml("tr") {
        return Some(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_first_tr_id(ce)
        {
            return Some(found);
        }
    }
    None
}

fn collect_all_table_para_ids(elem: &OoxmlElement, out: &mut Vec<rocx_contracts::NodeId>) {
    if elem.is_wml("tc") {
        for child in &elem.children {
            if let Some(ce) = child.as_element()
                && ce.is_wml("p")
            {
                out.push(ce.id);
            }
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_all_table_para_ids(ce, out);
        }
    }
}

fn build_m14_forms_protected_session() -> EditorSession {
    let ct = format!(
        r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_STYLES,
        rocx_store::CONTENT_TYPE_SETTINGS
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="r1" Type="{}" Target="styles.xml"/><Relationship Id="r2" Type="{}" Target="settings.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:sectPr><w:formProt w:val="0"/></w:sectPr></w:pPr><w:r><w:t>Sec1Open</w:t></w:r></w:p>
            <w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>Sec2Protected</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="4680"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>LockedRow</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
            <w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>Sec3Protected</w:t></w:r></w:p>
            <w:p><w:r><w:t>Sec4Open</w:t></w:r></w:p>
            <w:sectPr><w:formProt w:val="0"/></w:sectPr>
        </w:body></w:document>"#
    );
    let settings_xml = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let zip = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &rocx_contracts::ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;
    let mut forms_s =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("sess");
    let p_open = forms_s.store().body().index().paragraphs()[0];
    let part_id = forms_s.package().main_part_id().clone();
    forms_s
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p_open,
                utf16_offset: 0,
            },
        ))
        .expect("select open");
    forms_s
}

fn assert_m14_table_row_height_valid_hostile_and_forms(read_dir: &Path, write_dir: &Path) {
    let mut session = new_confined_emoji_session(read_dir.to_path_buf(), write_dir.to_path_buf());
    exec_cmd(
        &mut session,
        "table.insert",
        json!({ "rows": 2, "cols": 2 }),
    )
    .expect("insert 2x2 table");

    let r1 = exec_cmd(
        &mut session,
        "table.rowHeight",
        json!({ "heightPt": 24.0, "rule": "exact" }),
    )
    .expect("heightPt exact");
    assert_eq!(r1.data["heightTwips"], json!(480));
    assert_eq!(r1.data["rule"], json!("exact"));

    let r2 = exec_cmd(
        &mut session,
        "table.rowHeight",
        json!({ "heightTwips": 600, "rule": "atLeast" }),
    )
    .expect("heightTwips atLeast");
    assert_eq!(r2.data["heightTwips"], json!(600));
    assert_eq!(r2.data["rule"], json!("atLeast"));

    let r3 = exec_cmd(
        &mut session,
        "table.rowHeight",
        json!({ "heightPt": 18.0, "rule": null }),
    )
    .expect("heightPt null rule");
    assert_eq!(r3.data["heightTwips"], json!(360));
    assert_eq!(r3.data["rule"], Value::Null);

    let r4 =
        exec_cmd(&mut session, "table.rowHeight", json!({ "rule": "auto" })).expect("auto rule");
    assert_eq!(r4.data["rule"], json!("auto"));

    let before_undo = canonical_ooxml_hash(session.package().main_part());
    exec_cmd(&mut session, "edit.undo", json!({})).expect("undo rowHeight");
    assert_ne!(
        canonical_ooxml_hash(session.package().main_part()),
        before_undo
    );
    exec_cmd(&mut session, "edit.redo", json!({})).expect("redo rowHeight");
    assert_eq!(
        canonical_ooxml_hash(session.package().main_part()),
        before_undo
    );

    for bad_params in [
        json!({}),
        json!({ "heightTwips": -1 }),
        json!({ "heightTwips": 31_681 }),
        json!({ "heightPt": -1.0 }),
        json!({ "heightPt": 1584.5 }),
        json!({ "heightPt": "NaN" }),
        json!({ "heightPt": 1e308 }),
        json!({ "heightTwips": 200, "heightPt": 10.0 }),
        json!({ "rule": "invalidRule" }),
        json!({ "heightPt": 20.0, "extra": 1 }),
    ] {
        assert!(
            matches!(
                exec_cmd(&mut session, "table.rowHeight", bad_params),
                Err(CommandError::BadRequest(_))
            ),
            "table.rowHeight must reject hostile params with BadRequest"
        );
    }
    assert_package_valid(&session, "m14 table.rowHeight roundtrip");

    let mut forms_s = build_m14_forms_protected_session();
    let tr_id = find_first_tr_id(&forms_s.package().main_part().root).expect("tr id");
    let before_digest = semantic_digest(forms_s.package());
    let err = exec_cmd(
        &mut forms_s,
        "table.rowHeight",
        json!({ "rowId": tr_id.0, "heightTwips": 720, "rule": "exact" }),
    )
    .expect_err("explicit Forms-protected rowId must reject");
    assert!(matches!(
        err,
        CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ));
    assert_eq!(semantic_digest(forms_s.package()), before_digest);
    assert_package_valid(&forms_s, "m14 table.rowHeight forms protection");
}

fn assert_m14_move_range_valid_hostile_and_protections(read_dir: &Path, write_dir: &Path) {
    let mut session = new_confined_emoji_session(read_dir.to_path_buf(), write_dir.to_path_buf());
    let p0_init = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0_init,
                utf16_offset: 4,
            },
        ))
        .expect("caret end of p0");
    exec_cmd(&mut session, "edit.splitParagraph", json!({})).expect("split");
    exec_cmd(
        &mut session,
        "edit.insertText",
        json!({ "text": "Second Line" }),
    )
    .expect("insert second");
    let paras = session.store().body().index().paragraphs().to_vec();
    let (p0, p1) = (paras[0], paras[1]);

    // Self-overlap rejection.
    assert!(matches!(
        exec_cmd(
            &mut session,
            "edit.moveRange",
            json!({
                "sourceStartParagraphId": p0.0,
                "sourceStartOffset": 0,
                "sourceEndParagraphId": p0.0,
                "sourceEndOffset": 3,
                "targetParagraphId": p0.0,
                "targetOffset": 1,
                "copy": false
            })
        ),
        Err(CommandError::BadRequest(_))
    ));

    // Single-para copy + undo/redo.
    let copy_out = exec_cmd(
        &mut session,
        "edit.moveRange",
        json!({
            "sourceStartParagraphId": p0.0,
            "sourceStartOffset": 0,
            "sourceEndParagraphId": p0.0,
            "sourceEndOffset": 4,
            "targetParagraphId": p1.0,
            "targetOffset": 11,
            "copy": true
        }),
    )
    .expect("single-para copy");
    assert_eq!(copy_out.data["copied"], json!(true));
    let p1_elem = rocx_store::ops::find_element_in_part(session.package().main_part(), p1).unwrap();
    assert_eq!(project_final_paragraph_text(p1_elem), "Second LineA😀B");

    // Multi-para move + undo/redo.
    let before_multi = canonical_ooxml_hash(session.package().main_part());
    let move_out = exec_cmd(
        &mut session,
        "edit.moveRange",
        json!({
            "sourceStartParagraphId": p0.0,
            "sourceStartOffset": 1,
            "sourceEndParagraphId": p1.0,
            "sourceEndOffset": 6,
            "targetParagraphId": p1.0,
            "targetOffset": 11,
            "copy": false
        }),
    )
    .expect("multi-para move");
    assert_eq!(move_out.data["moved"], json!(true));
    let after_multi = canonical_ooxml_hash(session.package().main_part());
    exec_cmd(&mut session, "edit.undo", json!({})).expect("undo multi-para move");
    assert_eq!(
        canonical_ooxml_hash(session.package().main_part()),
        before_multi
    );
    exec_cmd(&mut session, "edit.redo", json!({})).expect("redo multi-para move");
    assert_eq!(
        canonical_ooxml_hash(session.package().main_part()),
        after_multi
    );
    assert_package_valid(&session, "m14 edit.moveRange move/copy undo/redo");

    // Track Changes blocking.
    exec_cmd(
        &mut session,
        "review.toggleTrackChanges",
        json!({ "enabled": true }),
    )
    .expect("enable track changes");
    let after_paras = session.store().body().index().paragraphs().to_vec();
    let tc_err = exec_cmd(
        &mut session,
        "edit.moveRange",
        json!({
            "sourceStartParagraphId": after_paras[0].0,
            "sourceStartOffset": 0,
            "sourceEndParagraphId": after_paras[0].0,
            "sourceEndOffset": 1,
            "targetParagraphId": after_paras[1].0,
            "targetOffset": 0,
            "copy": false
        }),
    )
    .expect_err("Track Changes must block edit.moveRange");
    assert!(matches!(
        tc_err,
        CommandError::Rejected(rocx_store::StoreRejection::TrackedChangesUnsupported)
    ));
    exec_cmd(
        &mut session,
        "review.toggleTrackChanges",
        json!({ "enabled": false }),
    )
    .expect("disable track changes");

    // Cross-cell / different-parent rejection.
    exec_cmd(
        &mut session,
        "table.insert",
        json!({ "rows": 1, "cols": 2 }),
    )
    .expect("insert 1x2 table");
    let mut cell_paras = Vec::new();
    collect_all_table_para_ids(&session.package().main_part().root, &mut cell_paras);
    assert!(cell_paras.len() >= 2);
    let part_id = session.package().main_part_id().clone();
    for (idx, &cp) in cell_paras[..2].iter().enumerate() {
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: cp,
                    utf16_offset: 0,
                },
            ))
            .expect("select cell para");
        exec_cmd(
            &mut session,
            "edit.insertText",
            json!({ "text": format!("Cell{idx}") }),
        )
        .expect("fill cell");
    }
    let before_cross = semantic_digest(session.package());
    let cross_err = exec_cmd(
        &mut session,
        "edit.moveRange",
        json!({
            "sourceStartParagraphId": cell_paras[0].0,
            "sourceStartOffset": 0,
            "sourceEndParagraphId": cell_paras[1].0,
            "sourceEndOffset": 3,
            "targetParagraphId": after_paras[0].0,
            "targetOffset": 0,
            "copy": false
        }),
    )
    .expect_err("cross-cell moveRange must reject");
    assert!(matches!(
        cross_err,
        CommandError::Rejected(rocx_store::StoreRejection::NotAdjacentSiblings)
    ));
    assert_eq!(semantic_digest(session.package()), before_cross);
    assert_package_valid(&session, "m14 cross-cell moveRange rejection");

    // Intermediate Forms protection rejection.
    let mut forms_s = build_m14_forms_protected_session();
    let f_paras = forms_s.store().body().index().paragraphs().to_vec();
    let before_forms = semantic_digest(forms_s.package());
    let forms_err = exec_cmd(
        &mut forms_s,
        "edit.moveRange",
        json!({
            "sourceStartParagraphId": f_paras[0].0,
            "sourceStartOffset": 1,
            "sourceEndParagraphId": f_paras[4].0,
            "sourceEndOffset": 3,
            "targetParagraphId": f_paras[4].0,
            "targetOffset": 4,
            "copy": false
        }),
    )
    .expect_err("intermediate Forms protection must reject moveRange");
    assert!(matches!(
        forms_err,
        CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ));
    assert_eq!(semantic_digest(forms_s.package()), before_forms);
    assert_package_valid(&forms_s, "m14 edit.moveRange intermediate Forms protection");
}

#[test]
fn m14_commands_registered_and_survive_hostile_params() {
    const M14_COMMANDS: &[&str] = &[
        "view.setTheme",
        "view.toggleDarkCanvas",
        "view.toggleGridlines",
        "view.toggleSnapToGrid",
        "view.toggleBaselineGrid",
        "view.toggleBoundaries",
        "view.setGridConfig",
        "table.rowHeight",
        "edit.moveRange",
    ];

    let start = Instant::now();
    let root = TempDirGuard::new("m14");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    fs::create_dir_all(&read_dir).expect("create read dir");
    fs::create_dir_all(&write_dir).expect("create write dir");

    let registry = CommandRegistry::default_builtin();
    let payloads = build_m14_hostile_payloads();

    for &cmd_id in M14_COMMANDS {
        let meta = registry.meta(cmd_id).unwrap_or_else(|| {
            panic!("M14 command `{cmd_id}` must be registered in builtin_registry")
        });
        assert_hostile_command_sweep(meta, &payloads, &read_dir, &write_dir);

        let mut session = new_confined_emoji_session(read_dir.clone(), write_dir.clone());
        let cmd = CommandId::new(cmd_id).expect("valid CommandId");
        for payload in &payloads {
            if let Err(err) =
                session.execute_command(CommandRequest::new(cmd.clone(), payload.clone()))
            {
                let _ = err.control_error_code();
                let _ = err.disabled_reason_key();
            }
            assert_package_valid(&session, cmd_id);
        }
    }

    assert_m14_view_valid_and_hostile(&read_dir, &write_dir);
    assert_m14_table_row_height_valid_hostile_and_forms(&read_dir, &write_dir);
    assert_m14_move_range_valid_hostile_and_protections(&read_dir, &write_dir);

    assert!(
        start.elapsed().as_secs_f64() < 5.0,
        "M14 hostile fuzz exceeded budget: {:?}",
        start.elapsed()
    );
}

fn build_m15_hostile_payloads() -> Vec<Value> {
    let mut payloads = hostile_object_payloads();
    let huge_text = "X".repeat(64 * 1024);
    let over_4k = "Y".repeat(4097);
    let xml_control = "\u{0000}\u{0001}\u{001F}\u{FFFE}";
    payloads.extend([
        json!({ "scale": 0.5 }),
        json!({ "scale": 2.5 }),
        json!({ "scale": "NaN" }),
        json!({ "scale": 1e308 }),
        json!({ "scale": 1.0, "uiScale": 1.5 }),
        json!({ "showStyleSpotlight": "yes" }),
        json!({ "collapsed": "yes" }),
        json!({ "ribbonCollapsed": 42 }),
        json!({ "title": xml_control }),
        json!({ "description": over_4k }),
        json!({ "creator": "Ada", "author": "Bob" }),
        json!({ "kind": "unknownKind" }),
        json!({ "kind": "page", "value": 0 }),
        json!({ "kind": "page", "value": 999_999 }),
        json!({ "kind": "bookmark", "value": huge_text }),
        json!({ "kind": "page", "target": "line", "value": 1 }),
        json!({ "kind": "line", "direction": "sideways" }),
        json!({ "limit": -1 }),
        json!({ "limit": "many" }),
        json!({ "symbol": "" }),
        json!({ "symbol": xml_control }),
        json!({ "symbol": "ABCDEFGHIJKLMNOPQ" }),
        json!({ "symbol": "§", "text": "©" }),
        json!({ "codePoint": 0 }),
        json!({ "codePoint": 0xD800 }),
        json!({ "codePoint": 0x110000 }),
        json!({ "symbol": "§", "font": xml_control }),
        json!({ "lang": "fr-FR", "scope": "invalidScope" }),
        json!({ "lang": "fr-FR", "scope": "document", "paragraphId": 1 }),
        json!({ "lang": xml_control, "scope": "document" }),
        json!({ "decorative": "yes" }),
        json!({ "drawingId": u64::MAX, "decorative": true }),
        json!({ "hyperlink": "javascript:alert(1)", "decorative": false }),
        json!({ "extra": true }),
        deeply_nested_json(MAX_COMMAND_PARAMS_DEPTH + 2),
    ]);
    payloads
}

fn assert_m15_view_and_properties_roundtrip(read_dir: &Path, write_dir: &Path) {
    let mut session = new_confined_emoji_session(read_dir.to_path_buf(), write_dir.to_path_buf());

    for (params, expected) in [
        (json!({ "scale": 0.75 }), 0.75_f32),
        (json!({ "uiScale": 1.25 }), 1.25_f32),
        (json!({ "factor": 2.0 }), 2.0_f32),
    ] {
        let out = exec_cmd(&mut session, "view.setUiScale", params).expect("valid uiScale");
        assert!((session.ui_scale().factor() - expected).abs() < 1e-4);
        assert!((out.data["scale"].as_f64().expect("f64") - f64::from(expected)).abs() < 1e-4);
    }

    let spot_on = exec_cmd(&mut session, "view.toggleStyleSpotlight", json!({})).expect("toggle");
    assert_eq!(spot_on.data["showStyleSpotlight"], json!(true));
    assert!(session.show_style_spotlight());
    let spot_off = exec_cmd(
        &mut session,
        "view.toggleStyleSpotlight",
        json!({ "showStyleSpotlight": false }),
    )
    .expect("explicit off");
    assert_eq!(spot_off.data["showStyleSpotlight"], json!(false));

    let rib_on = exec_cmd(&mut session, "view.toggleRibbonCollapsed", json!({})).expect("toggle");
    assert_eq!(rib_on.data["ribbonCollapsed"], json!(true));
    assert!(session.ribbon_collapsed());
    let rib_off = exec_cmd(
        &mut session,
        "view.toggleRibbonCollapsed",
        json!({ "collapsed": false }),
    )
    .expect("explicit off");
    assert_eq!(rib_off.data["ribbonCollapsed"], json!(false));

    let init_props = exec_cmd(&mut session, "doc.getProperties", json!({})).expect("getProperties");
    assert!(!init_props.changed);
    assert!(init_props.data["core"]["title"].is_null());

    let set_out = exec_cmd(
        &mut session,
        "doc.setProperties",
        json!({
            "title": "M15 Spec",
            "author": "Ada",
            "subject": "Parity",
            "keywords": "rocx,m15",
            "description": "Roundtrip test",
            "category": "QA"
        }),
    )
    .expect("setProperties");
    assert!(set_out.changed);
    assert_eq!(set_out.data["core"]["title"], json!("M15 Spec"));
    assert_eq!(set_out.data["core"]["creator"], json!("Ada"));

    let got_props = exec_cmd(&mut session, "doc.getProperties", json!({})).expect("getProperties");
    assert_eq!(got_props.data["core"]["title"], json!("M15 Spec"));
    assert_eq!(got_props.data["core"]["category"], json!("QA"));

    exec_cmd(&mut session, "edit.undo", json!({})).expect("undo setProperties");
    let undone_props =
        exec_cmd(&mut session, "doc.getProperties", json!({})).expect("getProperties after undo");
    assert!(undone_props.data["core"]["title"].is_null());
    exec_cmd(&mut session, "edit.redo", json!({})).expect("redo setProperties");
    let redone_props =
        exec_cmd(&mut session, "doc.getProperties", json!({})).expect("getProperties after redo");
    assert_eq!(redone_props.data["core"]["title"], json!("M15 Spec"));

    for (cmd_id, bad) in [
        ("view.setUiScale", json!({})),
        ("view.setUiScale", json!({ "scale": 0.74 })),
        ("view.setUiScale", json!({ "scale": 2.01 })),
        ("view.setUiScale", json!({ "scale": 1.0, "uiScale": 1.5 })),
        ("view.setUiScale", json!({ "scale": "NaN" })),
        ("view.toggleStyleSpotlight", json!({ "extra": 1 })),
        ("view.toggleRibbonCollapsed", json!({ "collapsed": "no" })),
        ("doc.getProperties", json!({ "extra": 1 })),
        ("doc.setProperties", json!({})),
        ("doc.setProperties", json!({ "title": "Bad\u{0000}Title" })),
        (
            "doc.setProperties",
            json!({ "description": "x".repeat(4097) }),
        ),
        (
            "doc.setProperties",
            json!({ "creator": "A", "author": "B" }),
        ),
    ] {
        assert!(
            matches!(
                exec_cmd(&mut session, cmd_id, bad),
                Err(CommandError::BadRequest(_))
            ),
            "`{cmd_id}` must reject hostile params with BadRequest"
        );
    }
    assert_package_valid(&session, "m15 view and properties roundtrip");
}

fn assert_m15_symbol_language_and_decorative_roundtrip(read_dir: &Path, write_dir: &Path) {
    let mut session = new_confined_emoji_session(read_dir.to_path_buf(), write_dir.to_path_buf());
    exec_cmd(&mut session, "edit.splitParagraph", json!({})).expect("split");
    exec_cmd(&mut session, "edit.insertText", json!({ "text": "Second" })).expect("insert");

    let sym1 = exec_cmd(&mut session, "insert.symbol", json!({ "symbol": "§" })).expect("sym §");
    assert!(sym1.changed);
    let sym2 = exec_cmd(
        &mut session,
        "insert.symbol",
        json!({ "codePoint": 8364, "font": "Arial" }),
    )
    .expect("sym euro");
    assert_eq!(sym2.data["symbol"], json!("€"));

    let text_after_sym = exec_cmd(&mut session, "doc.getText", json!({})).expect("getText");
    let body = text_after_sym.data["text"].as_str().expect("text");
    assert!(body.contains("Second§€"));

    exec_cmd(&mut session, "edit.undo", json!({})).expect("undo sym2");
    exec_cmd(&mut session, "edit.redo", json!({})).expect("redo sym2");

    let lang_out = exec_cmd(
        &mut session,
        "proof.setRunLanguage",
        json!({ "lang": "fr-FR", "scope": "document" }),
    )
    .expect("whole doc lang");
    assert!(lang_out.changed);
    assert_eq!(lang_out.data["scope"], json!("document"));
    assert_eq!(lang_out.data["paragraphsUpdated"], json!(2));

    let clear_lang = exec_cmd(
        &mut session,
        "proof.setRunLanguage",
        json!({ "lang": null, "scope": "document" }),
    )
    .expect("clear doc lang");
    assert!(clear_lang.changed);
    exec_cmd(&mut session, "edit.undo", json!({})).expect("undo clear lang");

    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let img_out = exec_cmd(
        &mut session,
        "image.insert",
        json!({ "bytesBase64": png_b64, "contentType": "image/png", "name": "Deco", "altText": "Spacer" }),
    )
    .expect("insert image");
    let drawing_id = img_out.data["drawingId"].as_u64().expect("drawingId");

    exec_cmd(
        &mut session,
        "image.altText",
        json!({ "drawingId": drawing_id, "decorative": true, "altText": "" }),
    )
    .expect("mark decorative");
    let objs = exec_cmd(&mut session, "doc.listObjects", json!({ "kind": "images" }))
        .expect("list images");
    assert_eq!(objs.data["images"][0]["decorative"], json!(true));

    exec_cmd(
        &mut session,
        "image.altText",
        json!({ "drawingId": drawing_id, "decorative": false, "altText": "Diagram" }),
    )
    .expect("unmark decorative");
    let objs_after = exec_cmd(&mut session, "doc.listObjects", json!({ "kind": "images" }))
        .expect("list images after");
    assert_eq!(objs_after.data["images"][0]["decorative"], json!(false));
    assert_eq!(objs_after.data["images"][0]["altText"], json!("Diagram"));

    for (cmd_id, bad) in [
        ("insert.symbol", json!({})),
        ("insert.symbol", json!({ "symbol": "\u{0000}" })),
        ("insert.symbol", json!({ "codePoint": 0xD800 })),
        ("insert.symbol", json!({ "symbol": "§", "text": "©" })),
        ("proof.setRunLanguage", json!({ "scope": "document" })),
        (
            "proof.setRunLanguage",
            json!({ "lang": "fr-FR", "scope": "bogus" }),
        ),
        (
            "proof.setRunLanguage",
            json!({ "lang": "fr-FR", "scope": "document", "paragraphId": 1 }),
        ),
        (
            "image.altText",
            json!({ "drawingId": drawing_id, "decorative": "yes" }),
        ),
        (
            "image.altText",
            json!({ "drawingId": u64::MAX, "decorative": true }),
        ),
    ] {
        assert!(
            exec_cmd(&mut session, cmd_id, bad).is_err(),
            "`{cmd_id}` must reject hostile params"
        );
    }
    assert_package_valid(&session, "m15 symbol, lang, and decorative image");
}

fn assert_m15_objects_goto_and_readonly(read_dir: &Path, write_dir: &Path) {
    let mut session = new_confined_emoji_session(read_dir.to_path_buf(), write_dir.to_path_buf());
    exec_cmd(&mut session, "insert.bookmark", json!({ "name": "BmOne" })).expect("bookmark");
    exec_cmd(
        &mut session,
        "table.insert",
        json!({ "rows": 2, "cols": 2, "insertAfter": true }),
    )
    .expect("table");

    let all_objs = exec_cmd(&mut session, "doc.listObjects", json!({})).expect("listObjects");
    assert!(!all_objs.changed);
    assert_eq!(all_objs.data["counts"]["tables"], json!(1));
    assert_eq!(all_objs.data["counts"]["bookmarks"], json!(1));

    let limited =
        exec_cmd(&mut session, "doc.listObjects", json!({ "limit": 0 })).expect("limit 0");
    assert_eq!(limited.data["tables"], json!([]));

    let goto_bm = exec_cmd(
        &mut session,
        "nav.goTo",
        json!({ "kind": "bookmark", "value": "BmOne" }),
    )
    .expect("goTo bookmark");
    assert!(!goto_bm.changed);

    let goto_p1 = exec_cmd(
        &mut session,
        "nav.goTo",
        json!({ "kind": "page", "value": 1 }),
    )
    .expect("goTo page 1");
    assert_eq!(goto_p1.data["kind"], json!("page"));

    let p0 = session.store().body().index().paragraphs()[0];
    let goto_pid = exec_cmd(
        &mut session,
        "nav.goTo",
        json!({ "paragraphId": p0.0, "utf16Offset": 2 }),
    )
    .expect("goTo paragraphId clamps mid-surrogate");
    assert_eq!(goto_pid.data["utf16Offset"], json!(1));

    for (cmd_id, bad) in [
        ("doc.listObjects", json!({ "kind": "bogus" })),
        ("doc.listObjects", json!({ "limit": -1 })),
        ("doc.listObjects", json!({ "extra": 1 })),
        ("nav.goTo", json!({})),
        ("nav.goTo", json!({ "kind": "page", "value": 999 })),
        (
            "nav.goTo",
            json!({ "kind": "bookmark", "value": "Missing" }),
        ),
        ("nav.goTo", json!({ "kind": "unknown", "value": 1 })),
        ("nav.goTo", json!({ "paragraphId": u64::MAX })),
    ] {
        assert!(
            matches!(
                exec_cmd(&mut session, cmd_id, bad),
                Err(CommandError::BadRequest(_))
            ),
            "`{cmd_id}` must reject hostile params with BadRequest"
        );
    }

    exec_cmd(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .expect("enable readOnly");
    for (cmd_id, params) in [
        ("doc.setProperties", json!({ "title": "Blocked" })),
        ("insert.symbol", json!({ "symbol": "©" })),
        (
            "proof.setRunLanguage",
            json!({ "lang": "de-DE", "scope": "document" }),
        ),
    ] {
        let err = exec_cmd(&mut session, cmd_id, params).expect_err("readOnly must reject");
        assert_eq!(
            err.control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected
        );
    }
    assert_package_valid(&session, "m15 objects, goto, and readonly");
}

#[test]
fn m15_commands_registered_and_survive_hostile_params() {
    const M15_COMMANDS: &[&str] = &[
        "view.setUiScale",
        "view.toggleStyleSpotlight",
        "view.toggleRibbonCollapsed",
        "doc.getProperties",
        "doc.setProperties",
        "doc.listObjects",
        "nav.goTo",
        "insert.symbol",
        "proof.setRunLanguage",
        "image.altText",
    ];

    let start = Instant::now();
    let root = TempDirGuard::new("m15");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    fs::create_dir_all(&read_dir).expect("create read dir");
    fs::create_dir_all(&write_dir).expect("create write dir");

    let registry = CommandRegistry::default_builtin();
    let payloads = build_m15_hostile_payloads();

    for &cmd_id in M15_COMMANDS {
        let meta = registry.meta(cmd_id).unwrap_or_else(|| {
            panic!("M15 command `{cmd_id}` must be registered in builtin_registry")
        });
        assert_hostile_command_sweep(meta, &payloads, &read_dir, &write_dir);

        let mut session = new_confined_emoji_session(read_dir.clone(), write_dir.clone());
        let cmd = CommandId::new(cmd_id).expect("valid CommandId");
        for payload in &payloads {
            if let Err(err) =
                session.execute_command(CommandRequest::new(cmd.clone(), payload.clone()))
            {
                let _ = err.control_error_code();
                let _ = err.disabled_reason_key();
            }
            assert_package_valid(&session, cmd_id);
        }
    }

    assert_m15_view_and_properties_roundtrip(&read_dir, &write_dir);
    assert_m15_symbol_language_and_decorative_roundtrip(&read_dir, &write_dir);
    assert_m15_objects_goto_and_readonly(&read_dir, &write_dir);

    assert!(
        start.elapsed().as_secs_f64() < 5.0,
        "M15 hostile fuzz exceeded budget: {:?}",
        start.elapsed()
    );
}

fn build_m16_hostile_payloads() -> Vec<Value> {
    let mut payloads = hostile_object_payloads();
    payloads.extend([
        json!({ "extra": 1 }),
        json!({ "ligatures": "bogus", "charScalePct": 700, "kerningMinPt": -5.0 }),
        json!({ "stylisticSets": ["ss99", "bad"] }),
        json!({ "axes": [{ "tag": "bad", "value": 400.0 }] }),
        json!({ "axes": [{ "tag": "wght", "value": "NaN" }] }),
        json!({ "family": "\u{0000}" }),
        json!({ "mode": "dropped", "lines": 0, "distancePt": -1.0, "charCount": 11 }),
        json!({ "mode": "dropped", "lines": 11, "distancePt": 73.0, "charCount": 0 }),
        json!({ "mode": "multiLine", "extra": true }),
        json!({ "presetId": "DoesNotExist" }),
        json!({ "presetId": "CompactNarrow", "insertBreak": true, "breakType": "diagonal" }),
        json!({ "styleId": "Bad\u{0000}Style", "rowBandSize": -1 }),
        json!({ "sourceStyleId": "Heading1", "newStyleId": "BadDup", "newName": "Bad" }),
        json!({ "styleId": "MissingStyleId" }),
        json!({ "sticky": "yes" }),
        json!({ "query": "(a+)+b", "matchMode": "regex", "scope": "activeStory" }),
        json!({ "query": "a{999999}", "matchMode": "regex", "replacement": "x" }),
        json!({ "query": "", "findFormat": {} }),
        json!({ "query": "x", "findFormat": { "fontSizePt": -10.0 } }),
        json!({ "query": "x", "replaceFormat": { "fontSizePt": -4.0 } }),
    ]);
    payloads
}

fn assert_m16_typography_and_drop_cap_roundtrip(read_dir: &Path, write_dir: &Path) {
    let mut session = new_confined_emoji_session(read_dir.to_path_buf(), write_dir.to_path_buf());
    let p0 = session.store().body().index().paragraphs()[0];
    exec_cmd(
        &mut session,
        "doc.setSelection",
        json!({ "nodeId": p0.0, "anchorOffset": 0, "focusOffset": 3 }),
    )
    .expect("select p0");

    let caps = exec_cmd(
        &mut session,
        "font.capabilities",
        json!({ "family": "Carlito" }),
    )
    .expect("font.capabilities");
    assert_eq!(caps.data["family"], json!("Carlito"));

    let ot = exec_cmd(
        &mut session,
        "text.openType",
        json!({
            "ligatures": "standardContextual",
            "numForm": "oldStyle",
            "numSpacing": "tabular",
            "contextualAlternates": true,
            "stylisticSets": ["ss01", "ss04"],
            "charScalePct": 115,
            "kerningMinPt": 10.0
        }),
    )
    .expect("text.openType");
    assert!(ot.changed);

    let vars = exec_cmd(
        &mut session,
        "text.fontVariations",
        json!({
            "axes": [
                { "tag": "wght", "value": 650.0 },
                { "tag": "wdth", "value": 95.0 }
            ]
        }),
    )
    .expect("text.fontVariations");
    assert!(vars.changed);

    let dc = exec_cmd(
        &mut session,
        "paragraph.dropCap",
        json!({
            "mode": "dropped",
            "lines": 3,
            "distancePt": 6.0,
            "charCount": 1,
            "fontFamily": "Caladea"
        }),
    )
    .expect("paragraph.dropCap");
    assert!(dc.changed);

    let comp = exec_cmd(
        &mut session,
        "doc.setParagraphComposer",
        json!({ "mode": "multiLine" }),
    )
    .expect("doc.setParagraphComposer");
    assert!(comp.changed);

    for (cmd_id, bad) in [
        ("text.openType", json!({ "charScalePct": 700 })),
        ("text.openType", json!({ "kerningMinPt": -1.0 })),
        ("text.openType", json!({ "ligatures": "bogus" })),
        (
            "text.fontVariations",
            json!({ "axes": [{ "tag": "bad", "value": 400.0 }] }),
        ),
        (
            "text.fontVariations",
            json!({ "axes": [{ "tag": "wght", "value": "NaN" }] }),
        ),
        (
            "paragraph.dropCap",
            json!({ "mode": "dropped", "lines": 0 }),
        ),
        (
            "paragraph.dropCap",
            json!({ "mode": "dropped", "lines": 11 }),
        ),
        (
            "paragraph.dropCap",
            json!({ "mode": "dropped", "charCount": 0 }),
        ),
        (
            "paragraph.dropCap",
            json!({ "mode": "dropped", "charCount": 11 }),
        ),
        (
            "paragraph.dropCap",
            json!({ "mode": "dropped", "distancePt": -1.0 }),
        ),
        ("doc.setParagraphComposer", json!({ "mode": "bogus" })),
    ] {
        assert!(
            matches!(
                exec_cmd(&mut session, cmd_id, bad),
                Err(CommandError::BadRequest(_))
            ),
            "`{cmd_id}` must reject hostile params with BadRequest"
        );
    }
    assert_package_valid(&session, "m16 typography and dropCap roundtrip");
}

fn assert_m16_styles_presets_and_painter_roundtrip(read_dir: &Path, write_dir: &Path) {
    let pkg = rocx_store::new_document_from_template(
        &rocx_store::embedded_default_normal_dotx(),
        None,
        true,
    )
    .expect("template pkg");
    let mut session = EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            sandbox: PathSandbox::confined(
                vec![read_dir.to_path_buf()],
                vec![write_dir.to_path_buf()],
            ),
            ..SessionConfig::default()
        },
    )
    .expect("session");
    let p0 = session.store().body().index().paragraphs()[0];

    let presets = exec_cmd(&mut session, "section.listPresets", json!({})).expect("listPresets");
    assert!(!presets.changed);
    assert!(
        presets.data["presets"]
            .as_array()
            .is_some_and(|arr| !arr.is_empty())
    );

    let applied = exec_cmd(
        &mut session,
        "section.applyPreset",
        json!({ "presetId": "CompactNarrow" }),
    )
    .expect("applyPreset");
    assert!(applied.changed);

    exec_cmd(
        &mut session,
        "style.createTableStyle",
        json!({
            "styleId": "M16Grid",
            "name": "M16 Grid",
            "rowBandSize": 1,
            "colBandSize": 1,
            "cellFillHex": "FAFAFA"
        }),
    )
    .expect("createTableStyle");

    exec_cmd(
        &mut session,
        "style.duplicateTableStyle",
        json!({
            "sourceStyleId": "M16Grid",
            "newStyleId": "M16GridCopy",
            "newName": "M16 Grid Copy"
        }),
    )
    .expect("duplicateTableStyle");

    exec_cmd(&mut session, "edit.insertText", json!({ "text": "Styled" })).expect("insert");
    exec_cmd(&mut session, "edit.splitParagraph", json!({})).expect("split");
    exec_cmd(&mut session, "edit.insertText", json!({ "text": "Second" })).expect("insert 2");
    let pids = session.store().body().index().paragraphs().to_vec();
    for pid in &pids {
        exec_cmd(
            &mut session,
            "doc.setSelection",
            json!({ "nodeId": pid.0, "anchorOffset": 0, "focusOffset": 3 }),
        )
        .expect("select");
        exec_cmd(
            &mut session,
            "style.apply",
            json!({ "styleId": "Heading1" }),
        )
        .expect("apply h1");
    }
    exec_cmd(
        &mut session,
        "doc.setSelection",
        json!({ "nodeId": p0.0, "anchorOffset": 0, "focusOffset": 4 }),
    )
    .expect("select p0");
    exec_cmd(&mut session, "text.bold", json!({ "value": true })).expect("bold");
    exec_cmd(&mut session, "style.updateFromSelection", json!({})).expect("updateFromSelection");

    let sel_all = exec_cmd(
        &mut session,
        "style.selectAllInstances",
        json!({ "styleId": "Heading1" }),
    )
    .expect("selectAllInstances");
    assert_eq!(sel_all.data["count"], json!(2));

    let fp = exec_cmd(
        &mut session,
        "edit.formatPainterToggle",
        json!({ "sticky": true }),
    )
    .expect("formatPainterToggle sticky");
    assert!(session.format_painter().active && session.format_painter().sticky);
    assert!(fp.changed);
    assert_eq!(fp.data["sticky"], json!(true));
    exec_cmd(&mut session, "edit.formatPainterToggle", json!({})).expect("toggle off");
    assert!(!session.format_painter().active);

    for (cmd_id, bad) in [
        (
            "section.applyPreset",
            json!({ "presetId": "MissingPreset" }),
        ),
        (
            "style.createTableStyle",
            json!({ "styleId": "BadGrid", "name": "Bad", "rowBandSize": -1 }),
        ),
        (
            "style.duplicateTableStyle",
            json!({ "sourceStyleId": "Heading1", "newStyleId": "Dup", "newName": "Dup" }),
        ),
        ("style.selectAllInstances", json!({ "styleId": "Missing" })),
        ("edit.formatPainterToggle", json!({ "sticky": "yes" })),
    ] {
        assert!(
            matches!(
                exec_cmd(&mut session, cmd_id, bad),
                Err(CommandError::BadRequest(_))
            ),
            "`{cmd_id}` must reject hostile params with BadRequest"
        );
    }
    assert_package_valid(&session, "m16 styles presets and painter roundtrip");
}

fn assert_m16_search_redos_and_readonly(read_dir: &Path, write_dir: &Path) {
    let mut session = new_confined_emoji_session(read_dir.to_path_buf(), write_dir.to_path_buf());
    let p0 = session.store().body().index().paragraphs()[0];
    let evil_haystack = format!("{}!", "a".repeat(500));
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: format!("{evil_haystack} Item 42 "),
            }],
            TransactionOptions::interactive(),
        )
        .expect("seed redos haystack");

    // ReDoS pattern `(a+)+b` finishes deterministically in bounded linear time.
    let redos_start = Instant::now();
    let redos_find = exec_cmd(
        &mut session,
        "doc.find",
        json!({ "query": "(a+)+b", "matchMode": "regex", "scope": "activeStory" }),
    )
    .expect("bounded ReDoS find");
    assert_eq!(redos_find.data["totalMatches"], json!(0));
    assert!(
        redos_start.elapsed().as_secs_f64() < 1.0,
        "ReDoS find took too long: {:?}",
        redos_start.elapsed()
    );

    // Valid regex capture roundtrip via doc.find + doc.replace + doc.replaceAll.
    let found = exec_cmd(
        &mut session,
        "doc.find",
        json!({ "query": r"([A-Za-z]+)\s+(\d+)", "matchMode": "regex" }),
    )
    .expect("regex find");
    assert_eq!(found.data["totalMatches"], json!(1));
    assert_eq!(found.data["matches"][0]["captures"], json!(["Item", "42"]));

    let rep = exec_cmd(
        &mut session,
        "doc.replace",
        json!({
            "query": r"([A-Za-z]+)\s+(\d+)",
            "replacement": "$2-$1",
            "matchMode": "regex",
            "replaceFormat": { "bold": true }
        }),
    )
    .expect("regex replace");
    assert_eq!(rep.data["replaced"], json!(true));

    let rep_all = exec_cmd(
        &mut session,
        "doc.replaceAll",
        json!({
            "query": "",
            "findFormat": { "bold": true },
            "replaceFormat": { "italic": true }
        }),
    )
    .expect("format-only replaceAll");
    assert_eq!(rep_all.data["replacedCount"], json!(1));

    // Excessive quantifier `a{999999}` and malformed filter params reject with BadRequest.
    for (cmd_id, bad) in [
        (
            "doc.find",
            json!({ "query": "a{999999}", "matchMode": "regex" }),
        ),
        (
            "doc.replace",
            json!({ "query": "a{999999}", "replacement": "x", "matchMode": "regex" }),
        ),
        (
            "doc.replaceAll",
            json!({ "query": "a{999999}", "replacement": "x", "matchMode": "regex" }),
        ),
        ("doc.find", json!({ "query": "", "findFormat": {} })),
        (
            "doc.find",
            json!({ "query": "x", "findFormat": { "fontSizePt": -5.0 } }),
        ),
        ("doc.replace", json!({ "query": "x" })),
    ] {
        assert!(
            matches!(
                exec_cmd(&mut session, cmd_id, bad),
                Err(CommandError::BadRequest(_))
            ),
            "`{cmd_id}` must reject hostile/ReDoS params with BadRequest"
        );
    }

    // Read-only protection blocks mutating M16 commands cleanly.
    exec_cmd(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .expect("readOnly");
    for (cmd_id, params) in [
        ("text.openType", json!({ "ligatures": "none" })),
        ("text.fontVariations", json!({ "axes": [] })),
        ("paragraph.dropCap", json!({ "mode": "none" })),
        ("doc.setParagraphComposer", json!({ "mode": "multiLine" })),
        (
            "section.applyPreset",
            json!({ "presetId": "CompactNarrow" }),
        ),
        (
            "style.createTableStyle",
            json!({ "styleId": "RO", "name": "RO" }),
        ),
        ("style.updateFromSelection", json!({})),
        ("doc.replace", json!({ "query": "a", "replacement": "b" })),
        (
            "doc.replaceAll",
            json!({ "query": "a", "replacement": "b" }),
        ),
    ] {
        let err = exec_cmd(&mut session, cmd_id, params).expect_err("readOnly must reject");
        assert_eq!(
            err.control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected
        );
    }
    assert_package_valid(&session, "m16 search redos and readonly");
}

#[test]
fn m16_commands_registered_roundtrip_and_survive_hostile_redos_params() {
    const M16_COMMANDS: &[&str] = &[
        "text.openType",
        "text.fontVariations",
        "font.capabilities",
        "paragraph.dropCap",
        "doc.setParagraphComposer",
        "section.listPresets",
        "section.applyPreset",
        "style.createTableStyle",
        "style.duplicateTableStyle",
        "style.updateFromSelection",
        "style.selectAllInstances",
        "edit.formatPainterToggle",
        "doc.find",
        "doc.replace",
        "doc.replaceAll",
    ];

    let start = Instant::now();
    let root = TempDirGuard::new("m16");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    fs::create_dir_all(&read_dir).expect("create read dir");
    fs::create_dir_all(&write_dir).expect("create write dir");

    let registry = CommandRegistry::default_builtin();
    let payloads = build_m16_hostile_payloads();

    for &cmd_id in M16_COMMANDS {
        let meta = registry.meta(cmd_id).unwrap_or_else(|| {
            panic!("M16 command `{cmd_id}` must be registered in builtin_registry")
        });
        assert_hostile_command_sweep(meta, &payloads, &read_dir, &write_dir);

        let mut session = new_confined_emoji_session(read_dir.clone(), write_dir.clone());
        let cmd = CommandId::new(cmd_id).expect("valid CommandId");
        for payload in &payloads {
            if let Err(err) =
                session.execute_command(CommandRequest::new(cmd.clone(), payload.clone()))
            {
                let _ = err.control_error_code();
                let _ = err.disabled_reason_key();
            }
            assert_package_valid(&session, cmd_id);
        }
    }

    assert_m16_typography_and_drop_cap_roundtrip(&read_dir, &write_dir);
    assert_m16_styles_presets_and_painter_roundtrip(&read_dir, &write_dir);
    assert_m16_search_redos_and_readonly(&read_dir, &write_dir);

    assert!(
        start.elapsed().as_secs_f64() < 5.0,
        "M16 hostile fuzz exceeded budget: {:?}",
        start.elapsed()
    );
}

fn build_m17_hostile_payloads() -> Vec<Value> {
    let mut payloads = hostile_object_payloads();
    let long_formula = format!("=1{}", "+1".repeat(300));
    let deep_formula = format!("={}1{}", "(".repeat(20), ")".repeat(20));
    payloads.extend([
        json!({ "extra": 1 }),
        json!({ "action": "bogus", "kind": "header", "type": "default" }),
        json!({ "mode": "continuous", "start": 0, "countBy": 101, "distanceTwips": -1 }),
        json!({ "mode": "bogus" }),
        json!({ "suppress": "yes" }),
        json!({ "formula": "=10/0" }),
        json!({ "formula": long_formula }),
        json!({ "formula": deep_formula }),
        json!({ "keys": [{ "columnIndex": 0, "sortType": "bogus", "direction": "asc" }] }),
        json!({ "separator": "other", "customChar": "ab", "columnCount": 0 }),
        json!({ "preset": "unknownPreset", "initialLevel": 99 }),
        json!({ "startAt": -1, "restart": "yes" }),
        json!({ "label": "", "position": "sideways", "includeChapterLevel": 10 }),
        json!({ "targetKind": "bogus", "insertAs": "bogus" }),
        json!({ "level": 0, "text": "" }),
        json!({ "mainEntry": "\u{0000}", "markAll": "yes" }),
        json!({ "columns": 9, "headingLetter": "yes" }),
        json!({ "path": "../escape.txt" }),
        json!({ "path": r"\\evil\share\concordance.txt" }),
        json!({ "tag": "bad tag!", "url": "javascript:alert(1)" }),
        json!({ "style": "unknownStyle" }),
        json!({ "targetPath": "../secret.docx" }),
        json!({ "targetPath": r"\\evil\share\ch.docx" }),
        json!({ "relIds": [123] }),
        json!({ "outputPath": "../escape.docx" }),
    ]);
    payloads
}

fn new_confined_template_session(read_dir: &Path, write_dir: &Path) -> EditorSession {
    let pkg = rocx_store::new_document_from_template(
        &rocx_store::embedded_default_normal_dotx(),
        None,
        true,
    )
    .expect("template pkg");
    EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            sandbox: PathSandbox::confined(
                vec![read_dir.to_path_buf()],
                vec![write_dir.to_path_buf()],
            ),
            ..SessionConfig::default()
        },
    )
    .expect("template session")
}

fn assert_m17_hf_and_line_numbers(read_dir: &Path, write_dir: &Path) {
    let mut session = new_confined_template_session(read_dir, write_dir);
    let p0 = session.store().body().index().paragraphs()[0];
    exec_cmd(
        &mut session,
        "edit.insertText",
        json!({ "text": "Header Line Test" }),
    )
    .expect("insert text");

    let hf_create = exec_cmd(
        &mut session,
        "insert.headerFooter",
        json!({ "action": "create", "kind": "header", "type": "default" }),
    )
    .expect("create header");
    assert!(hf_create.changed);
    exec_cmd(
        &mut session,
        "insert.headerFooter",
        json!({ "action": "enter", "kind": "header", "type": "default" }),
    )
    .expect("enter header");
    let st = exec_cmd(&mut session, "headerFooter.state", json!({})).expect("hf state");
    assert_eq!(st.data["inHeaderFooter"], json!(true));
    exec_cmd(
        &mut session,
        "insert.headerFooter",
        json!({ "action": "setOptions", "differentFirstPage": true, "evenAndOddHeaders": true }),
    )
    .expect("hf options");
    exec_cmd(
        &mut session,
        "insert.headerFooter",
        json!({ "action": "setDistances", "headerDistanceTwips": 600, "footerDistanceTwips": 720 }),
    )
    .expect("hf distances");
    exec_cmd(
        &mut session,
        "insert.headerFooter",
        json!({ "action": "goToFooter" }),
    )
    .expect("goToFooter");
    exec_cmd(
        &mut session,
        "insert.headerFooter",
        json!({ "action": "close" }),
    )
    .expect("close hf");

    exec_cmd(
        &mut session,
        "doc.setSelection",
        json!({ "nodeId": p0.0, "anchorOffset": 0, "focusOffset": 0 }),
    )
    .expect("select p0");
    let ln_on = exec_cmd(
        &mut session,
        "layout.lineNumbers",
        json!({ "mode": "continuous", "start": 1, "countBy": 1, "distanceTwips": 360 }),
    )
    .expect("lineNumbers continuous");
    assert!(ln_on.changed);
    let supp = exec_cmd(
        &mut session,
        "paragraph.suppressLineNumbers",
        json!({ "suppress": true }),
    )
    .expect("suppressLineNumbers");
    assert!(supp.changed);
    exec_cmd(
        &mut session,
        "layout.lineNumbers",
        json!({ "mode": "none" }),
    )
    .expect("lineNumbers none");

    for (cmd_id, bad) in [
        ("insert.headerFooter", json!({ "action": "bogus" })),
        ("headerFooter.state", json!({ "sectionIndex": 99 })),
        ("layout.lineNumbers", json!({ "mode": "bogus" })),
        (
            "layout.lineNumbers",
            json!({ "mode": "continuous", "start": 0 }),
        ),
        (
            "layout.lineNumbers",
            json!({ "mode": "continuous", "countBy": 101 }),
        ),
        (
            "layout.lineNumbers",
            json!({ "mode": "continuous", "distanceTwips": -1 }),
        ),
        (
            "paragraph.suppressLineNumbers",
            json!({ "suppress": "yes" }),
        ),
    ] {
        assert!(
            exec_cmd(&mut session, cmd_id, bad).is_err(),
            "`{cmd_id}` must reject hostile params"
        );
    }
    assert_package_valid(&session, "m17 hf and line numbers");
}

fn assert_m17_table_formula_and_sort(read_dir: &Path, write_dir: &Path) {
    let mut session = new_confined_template_session(read_dir, write_dir);
    exec_cmd(
        &mut session,
        "edit.insertText",
        json!({ "text": "Name,Amount" }),
    )
    .expect("row0");
    exec_cmd(&mut session, "edit.splitParagraph", json!({})).expect("split 1");
    exec_cmd(
        &mut session,
        "edit.insertText",
        json!({ "text": "Beta,20" }),
    )
    .expect("row1");
    exec_cmd(&mut session, "edit.splitParagraph", json!({})).expect("split 2");
    exec_cmd(
        &mut session,
        "edit.insertText",
        json!({ "text": "Alpha,10" }),
    )
    .expect("row2");
    exec_cmd(&mut session, "edit.splitParagraph", json!({})).expect("split 3");
    exec_cmd(
        &mut session,
        "edit.insertText",
        json!({ "text": "Total,0" }),
    )
    .expect("row3");

    let pids: Vec<u64> = session
        .store()
        .body()
        .index()
        .paragraphs()
        .iter()
        .map(|p| p.0)
        .collect();
    let tbl = exec_cmd(
        &mut session,
        "table.convertTextToTable",
        json!({ "paragraphIds": pids, "separator": "comma", "columnCount": 2 }),
    )
    .expect("convertTextToTable");
    let tbl_id = tbl.data["tableId"].as_u64().expect("tableId");
    let cells: Vec<u64> = tbl.data["cellIds"]
        .as_array()
        .expect("cellIds")
        .iter()
        .map(|v| v.as_u64().expect("cell u64"))
        .collect();
    assert_eq!(cells.len(), 8);

    // Formula =SUM(ABOVE) in bottom-right cell + refreshFormulas.
    let f_ok = exec_cmd(
        &mut session,
        "table.formula",
        json!({ "cellId": cells[7], "formula": "=SUM(ABOVE)", "numberFormat": "#,##0.00" }),
    )
    .expect("table.formula SUM");
    assert_eq!(f_ok.data["result"], json!("30.00"));
    exec_cmd(
        &mut session,
        "table.refreshFormulas",
        json!({ "tableId": tbl_id }),
    )
    .expect("refreshFormulas");

    // Division by zero & cyclic formulas fail safely without panic or broken package.
    let div_zero = exec_cmd(
        &mut session,
        "table.formula",
        json!({ "cellId": cells[7], "formula": "=10/0" }),
    )
    .expect("div zero evaluates safely");
    assert_eq!(div_zero.data["result"], json!("!Zero Divide"));

    exec_cmd(
        &mut session,
        "table.formula",
        json!({ "cellId": cells[5], "formula": "=B4" }),
    )
    .expect("cycle A");
    let cyc_b = exec_cmd(
        &mut session,
        "table.formula",
        json!({ "cellId": cells[7], "formula": "=B3" }),
    )
    .expect("cycle B");
    assert_eq!(cyc_b.data["result"], json!("!Circular Ref"));

    // Formula DoS bounds: >512 len, >16 depth, >256 nodes.
    let too_long = format!("=1{}", "+1".repeat(300));
    let too_deep = format!("={}1{}", "(".repeat(18), ")".repeat(18));
    let too_many_nodes = format!("=1{}", "+1".repeat(140));
    for bad_f in [too_long, too_deep, too_many_nodes] {
        assert!(
            exec_cmd(
                &mut session,
                "table.formula",
                json!({ "cellId": cells[7], "formula": bad_f }),
            )
            .is_err(),
            "hostile formula over DoS bound must reject"
        );
    }

    // Sort table rows, then test vMerge rejection, then convertTableToText.
    exec_cmd(
        &mut session,
        "table.sort",
        json!({
            "tableId": tbl_id,
            "hasHeaderRow": true,
            "keys": [{ "columnIndex": 0, "sortType": "text", "direction": "asc" }]
        }),
    )
    .expect("table.sort");

    // Merge vertically (cells[2] and cells[4] in col 0) -> table.sort must reject vMerge.
    exec_cmd(
        &mut session,
        "table.mergeCells",
        json!({ "tableId": tbl_id, "cellIds": [cells[2], cells[4]] }),
    )
    .expect("vertical merge");
    assert!(
        exec_cmd(
            &mut session,
            "table.sort",
            json!({
                "tableId": tbl_id,
                "hasHeaderRow": true,
                "keys": [{ "columnIndex": 0, "sortType": "text", "direction": "asc" }]
            }),
        )
        .is_err(),
        "table.sort must reject vertically merged table"
    );

    exec_cmd(
        &mut session,
        "table.convertTableToText",
        json!({ "tableId": tbl_id, "separator": "tab" }),
    )
    .expect("convertTableToText");

    for bad_conv in [
        json!({ "separator": "other", "customChar": "ab" }),
        json!({ "separator": "comma", "columnCount": 0 }),
        json!({ "separator": "comma", "columnCount": 64 }),
    ] {
        assert!(exec_cmd(&mut session, "table.convertTextToTable", bad_conv).is_err());
    }
    assert_package_valid(&session, "m17 table formula sort and convert");
}

fn assert_m17_lists_captions_xref_index(read_dir: &Path, write_dir: &Path) {
    let mut session = new_confined_template_session(read_dir, write_dir);
    exec_cmd(
        &mut session,
        "edit.insertText",
        json!({ "text": "Chapter One" }),
    )
    .expect("h1");
    exec_cmd(
        &mut session,
        "style.apply",
        json!({ "styleId": "Heading1" }),
    )
    .expect("apply h1");
    exec_cmd(&mut session, "edit.splitParagraph", json!({})).expect("split 1");
    exec_cmd(
        &mut session,
        "edit.insertText",
        json!({ "text": "Rust keyword target" }),
    )
    .expect("body text");
    exec_cmd(&mut session, "edit.splitParagraph", json!({})).expect("split 2");
    exec_cmd(
        &mut session,
        "edit.insertText",
        json!({ "text": "List item two" }),
    )
    .expect("item 2");
    let pids = session.store().body().index().paragraphs().to_vec();
    let p_body = pids[1];
    let p_item2 = pids[2];

    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p_body,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p_item2,
                    utf16_offset: 0,
                },
            )
            .expect("select list range"),
        )
        .expect("set list range");

    exec_cmd(
        &mut session,
        "list.multilevel",
        json!({ "preset": "decimalOutline", "styleId": "M17List", "name": "M17 List", "applyToSelection": true }),
    )
    .expect("list.multilevel");
    exec_cmd(
        &mut session,
        "list.chapterNumbering",
        json!({ "preset": "chapterPrefix" }),
    )
    .expect("list.chapterNumbering");
    exec_cmd(
        &mut session,
        "doc.setSelection",
        json!({ "nodeId": p_item2.0, "anchorOffset": 0, "focusOffset": 0 }),
    )
    .expect("select p_item2");
    exec_cmd(
        &mut session,
        "list.setNumberingValue",
        json!({ "startAt": 4, "restart": true }),
    )
    .expect("list.setNumberingValue");
    exec_cmd(&mut session, "list.continueNumbering", json!({})).expect("list.continueNumbering");
    exec_cmd(&mut session, "list.restartNumbering", json!({})).expect("list.restartNumbering");
    let styles = exec_cmd(&mut session, "list.listStyles", json!({})).expect("list.listStyles");
    assert!(!styles.changed);

    exec_cmd(
        &mut session,
        "doc.setSelection",
        json!({ "nodeId": p_body.0, "anchorOffset": 0, "focusOffset": 4 }),
    )
    .expect("select p_body");
    exec_cmd(
        &mut session,
        "insert.caption",
        json!({ "anchorParagraphId": p_body.0, "label": "Figure", "text": "Sample Diagram", "bookmarkName": "fig1" }),
    )
    .expect("insert.caption");
    let targets = exec_cmd(
        &mut session,
        "doc.crossReferenceTargets",
        json!({ "targetKind": "heading" }),
    )
    .expect("doc.crossReferenceTargets");
    assert!(!targets.changed);
    exec_cmd(
        &mut session,
        "doc.setSelection",
        json!({ "nodeId": p_item2.0, "anchorOffset": 0, "focusOffset": 0 }),
    )
    .expect("select p_item2 for xref");
    exec_cmd(
        &mut session,
        "insert.crossReference",
        json!({ "targetKind": "bookmark", "bookmark": "fig1", "insertAs": "text" }),
    )
    .expect("insert.crossReference");
    exec_cmd(
        &mut session,
        "doc.setSelection",
        json!({ "nodeId": p_body.0, "anchorOffset": 0, "focusOffset": 4 }),
    )
    .expect("select p_body");
    exec_cmd(
        &mut session,
        "insert.tableOfFigures",
        json!({ "label": "Figure", "includeLabelAndNumber": true, "hyperlink": true }),
    )
    .expect("insert.tableOfFigures");
    exec_cmd(
        &mut session,
        "insert.markTcEntry",
        json!({ "paragraphId": p_body.0, "text": "Manual TC", "level": 2 }),
    )
    .expect("insert.markTcEntry");
    exec_cmd(
        &mut session,
        "insert.markIndexEntry",
        json!({ "paragraphId": p_body.0, "mainEntry": "Rust", "subEntry": "Safety" }),
    )
    .expect("insert.markIndexEntry");
    exec_cmd(
        &mut session,
        "insert.index",
        json!({ "columns": 2, "headingLetter": true }),
    )
    .expect("insert.index");

    // Concordance sandbox + entry limit checks.
    let conc_ok = read_dir.join("concordance.txt");
    fs::write(&conc_ok, "keyword\tIndexing:Keywords\n").expect("write conc");
    let conc_res = exec_cmd(
        &mut session,
        "index.applyConcordance",
        json!({ "path": conc_ok.to_string_lossy() }),
    )
    .expect("applyConcordance");
    assert_eq!(conc_res.data["ruleCount"], json!(1));

    let outside_dir = write_dir.parent().expect("root").join("outside_conc");
    fs::create_dir_all(&outside_dir).expect("outside_conc");
    let outside_conc = outside_dir.join("evil.txt");
    fs::write(&outside_conc, "Rust\tRust\n").expect("write evil conc");
    let over_conc = read_dir.join("over_2000.txt");
    let over_body: String = (0..2001).map(|i| format!("term{i}\tTerm {i}\n")).collect();
    fs::write(&over_conc, over_body).expect("write over conc");

    for bad_path in [
        "../outside_conc/evil.txt".to_owned(),
        r"\\evil\share\conc.txt".to_owned(),
        outside_conc.to_string_lossy().into_owned(),
    ] {
        assert!(
            matches!(
                exec_cmd(
                    &mut session,
                    "index.applyConcordance",
                    json!({ "path": bad_path })
                ),
                Err(CommandError::SandboxViolation(_))
            ),
            "hostile concordance path must fail closed with SandboxViolation"
        );
    }
    let junc_conc_dir = read_dir.join("junc_conc");
    create_dir_junction(&outside_dir, &junc_conc_dir);
    assert!(
        matches!(
            exec_cmd(
                &mut session,
                "index.applyConcordance",
                json!({ "path": junc_conc_dir.join("evil.txt").to_string_lossy() }),
            ),
            Err(CommandError::SandboxViolation(_))
        ),
        "directory junction escape on index.applyConcordance must fail with SandboxViolation"
    );

    let sym_conc = read_dir.join("sym_conc.txt");
    if try_create_file_symlink(&outside_conc, &sym_conc) {
        assert!(matches!(
            exec_cmd(
                &mut session,
                "index.applyConcordance",
                json!({ "path": sym_conc.to_string_lossy() }),
            ),
            Err(CommandError::SandboxViolation(_))
        ));
    }
    assert!(
        exec_cmd(
            &mut session,
            "index.applyConcordance",
            json!({ "path": over_conc.to_string_lossy() }),
        )
        .is_err(),
        "concordance > 2000 entries must reject"
    );

    exec_cmd(&mut session, "fields.updateAll", json!({})).expect("fields.updateAll");
    assert_package_valid(&session, "m17 lists captions xref and index");
}

fn save_blank_docx_for_master(path: &Path) {
    let mut s = EditorSession::from_package(
        rocx_store::new_document_from_template(
            &rocx_store::embedded_default_normal_dotx(),
            None,
            true,
        )
        .expect("template"),
        None,
        SessionConfig::default(),
    )
    .expect("blank");
    exec_cmd(&mut s, "edit.insertText", json!({ "text": "Chapter body" })).expect("insert");
    let bytes = s.package().to_bytes().expect("zip");
    fs::write(path, bytes).expect("write docx");
}

fn save_nested_master_docx(path: &Path, sub_target: &str) {
    let mut s = EditorSession::from_package(
        rocx_store::new_document_from_template(
            &rocx_store::embedded_default_normal_dotx(),
            None,
            true,
        )
        .expect("template"),
        None,
        SessionConfig::default(),
    )
    .expect("blank");
    exec_cmd(
        &mut s,
        "master.insertSubDocument",
        json!({ "targetPath": sub_target }),
    )
    .expect("nested subdoc");
    let bytes = s.package().to_bytes().expect("zip");
    fs::write(path, bytes).expect("write nested docx");
}

fn assert_linked_subdoc_sandbox_violation(session: &mut EditorSession, target_path: &str) {
    let inserted = exec_cmd(
        session,
        "master.insertSubDocument",
        json!({ "targetPath": target_path }),
    )
    .expect("insert hostile link");
    let rel_id = inserted.data["relId"]
        .as_str()
        .expect("hostile relId")
        .to_owned();
    let comp_err = exec_cmd(session, "master.compileBook", json!({}))
        .expect_err("hostile subdoc compileBook must fail");
    assert!(
        matches!(
            &comp_err,
            CommandError::SandboxViolation(msg)
                if !target_path.contains('/') || msg.contains("outside confined read roots")
        ),
        "hostile subdoc `{target_path}` on master.compileBook must fail with SandboxViolation (canonicalization escape for junctions), got {comp_err:?}"
    );
    let unlink_err = exec_cmd(
        session,
        "master.unlinkSubDocument",
        json!({ "relId": rel_id }),
    )
    .expect_err("hostile subdoc unlinkSubDocument must fail");
    assert!(
        matches!(
            &unlink_err,
            CommandError::SandboxViolation(msg)
                if !target_path.contains('/') || msg.contains("outside confined read roots")
        ),
        "hostile subdoc `{target_path}` on master.unlinkSubDocument must fail with SandboxViolation (canonicalization escape for junctions), got {unlink_err:?}"
    );
    exec_cmd(
        session,
        "master.removeSubDocument",
        json!({ "relId": rel_id }),
    )
    .expect("remove hostile link");
}

fn assert_m17_bibliography_master_and_readonly(read_dir: &Path, write_dir: &Path) {
    let work_dir = write_dir.join("m17_book");
    fs::create_dir_all(&work_dir).expect("book dir");
    let master_path = work_dir.join("master.docx");
    let ch1_path = work_dir.join("ch1.docx");
    let nested_dir = work_dir.join("chapters");
    fs::create_dir_all(&nested_dir).expect("chapters dir");
    let nested_ch1_path = nested_dir.join("ch1.docx");
    let out_book = work_dir.join("compiled.docx");
    save_blank_docx_for_master(&master_path);
    save_blank_docx_for_master(&ch1_path);
    save_blank_docx_for_master(&nested_ch1_path);

    let mut session = new_confined_template_session(&work_dir, &work_dir);
    exec_cmd(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .expect("save master");
    exec_cmd(
        &mut session,
        "edit.insertText",
        json!({ "text": "Master intro" }),
    )
    .expect("intro");

    // Bibliography roundtrip + customXml OOXML validity + hostile checks.
    exec_cmd(
        &mut session,
        "bibliography.upsertSource",
        json!({
            "tag": "Knuth1997",
            "sourceType": "Book",
            "title": "The Art of Computer Programming",
            "authors": [{ "first": "Donald", "last": "Knuth" }],
            "year": "1997",
            "publisher": "Addison-Wesley",
            "url": "https://example.com/taocp"
        }),
    )
    .expect("upsertSource");
    let srcs = exec_cmd(&mut session, "bibliography.listSources", json!({})).expect("listSources");
    assert_eq!(srcs.data["sources"].as_array().map(|a| a.len()), Some(1));
    exec_cmd(
        &mut session,
        "bibliography.setStyle",
        json!({ "style": "ieee" }),
    )
    .expect("setStyle");
    exec_cmd(
        &mut session,
        "bibliography.insertCitation",
        json!({ "tag": "Knuth1997", "pages": "10-12" }),
    )
    .expect("insertCitation");
    exec_cmd(
        &mut session,
        "bibliography.insertBibliography",
        json!({ "title": "References" }),
    )
    .expect("insertBibliography");
    exec_cmd(&mut session, "bibliography.updateBibliography", json!({}))
        .expect("updateBibliography");
    assert_package_valid(&session, "bibliography customXml OOXML");

    for (cmd_id, bad) in [
        (
            "bibliography.upsertSource",
            json!({ "tag": "bad tag!", "title": "X" }),
        ),
        (
            "bibliography.upsertSource",
            json!({ "tag": "BadUrl", "url": "javascript:alert(1)" }),
        ),
        ("bibliography.setStyle", json!({ "style": "bogus" })),
        (
            "bibliography.insertCitation",
            json!({ "tag": "MissingTag" }),
        ),
    ] {
        assert!(exec_cmd(&mut session, cmd_id, bad).is_err());
    }
    exec_cmd(
        &mut session,
        "bibliography.deleteSource",
        json!({ "tag": "Knuth1997" }),
    )
    .expect("deleteSource");

    // Master document roundtrip + hostile sandbox/cycle/cap checks.
    let ins_ch1 = exec_cmd(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .expect("insertSubDocument");
    let rel1 = ins_ch1.data["relId"].as_str().expect("relId").to_owned();
    let listed =
        exec_cmd(&mut session, "master.listSubDocuments", json!({})).expect("listSubDocuments");
    assert_eq!(listed.data["count"], json!(1));
    exec_cmd(
        &mut session,
        "master.reorderSubDocuments",
        json!({ "relIds": [rel1.clone()] }),
    )
    .expect("reorderSubDocuments");
    exec_cmd(
        &mut session,
        "master.compileBook",
        json!({ "outputPath": out_book.to_string_lossy(), "insertChapterSectionBreaks": true }),
    )
    .expect("compileBook export");
    assert!(out_book.exists());

    // Self-cycle rejection.
    let cyc = exec_cmd(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "master.docx" }),
    )
    .expect("insert self link");
    let cyc_rel = cyc.data["relId"].as_str().expect("cyc relId").to_owned();
    assert!(exec_cmd(&mut session, "master.compileBook", json!({})).is_err());
    exec_cmd(
        &mut session,
        "master.removeSubDocument",
        json!({ "relId": cyc_rel }),
    )
    .expect("remove cycle");

    // Nested subdocument depth > 1 rejection.
    let nested_path = work_dir.join("nested.docx");
    save_nested_master_docx(&nested_path, "ch1.docx");
    let nest = exec_cmd(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "nested.docx" }),
    )
    .expect("insert nested link");
    let nest_rel = nest.data["relId"].as_str().expect("nest relId").to_owned();
    assert!(exec_cmd(&mut session, "master.compileBook", json!({})).is_err());
    exec_cmd(
        &mut session,
        "master.removeSubDocument",
        json!({ "relId": nest_rel }),
    )
    .expect("remove nested");

    // Directory junction (unconditional on Windows & Unix) and file symlink escaping sandbox rejection.
    let outside_dir = write_dir.parent().expect("root").join("outside_master");
    fs::create_dir_all(&outside_dir).expect("outside_master");
    let outside_ch = outside_dir.join("secret.docx");
    save_blank_docx_for_master(&outside_ch);

    let junc_master_dir = work_dir.join("junc_master");
    create_dir_junction(&outside_dir, &junc_master_dir);
    assert!(
        matches!(
            exec_cmd(
                &mut session,
                "master.compileBook",
                json!({ "outputPath": junc_master_dir.join("evil_book.docx").to_string_lossy() }),
            ),
            Err(CommandError::SandboxViolation(_))
        ),
        "junction outputPath on master.compileBook must fail with SandboxViolation"
    );
    assert_linked_subdoc_sandbox_violation(&mut session, "junc_master/secret.docx");

    let sym_ch = work_dir.join("sym_ch.docx");
    if try_create_file_symlink(&outside_ch, &sym_ch) {
        assert_linked_subdoc_sandbox_violation(&mut session, "sym_ch.docx");
    }

    let outside_target = outside_ch.to_string_lossy().into_owned();
    assert_linked_subdoc_sandbox_violation(&mut session, &outside_target);

    for bad_sub in [
        "../secret.docx".to_owned(),
        r"\\evil\share\ch.docx".to_owned(),
        "not_a_docx.txt".to_owned(),
    ] {
        assert!(
            exec_cmd(
                &mut session,
                "master.insertSubDocument",
                json!({ "targetPath": bad_sub }),
            )
            .is_err(),
            "hostile subdoc path `{bad_sub}` must reject"
        );
    }
    exec_cmd(
        &mut session,
        "master.unlinkSubDocument",
        json!({ "relId": rel1 }),
    )
    .expect("unlinkSubDocument");

    // Valid nested relative subdocument path (`chapters/ch1.docx`) compiles and unlinks cleanly.
    let nested_rel_ins = exec_cmd(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "chapters/ch1.docx" }),
    )
    .expect("insert nested relative subdoc");
    let nested_rel_id = nested_rel_ins.data["relId"]
        .as_str()
        .expect("nested relId")
        .to_owned();
    exec_cmd(
        &mut session,
        "master.compileBook",
        json!({ "outputPath": out_book.to_string_lossy() }),
    )
    .expect("compileBook nested relative chapters/ch1.docx");
    exec_cmd(
        &mut session,
        "master.unlinkSubDocument",
        json!({ "relId": nested_rel_id }),
    )
    .expect("unlinkSubDocument nested relative chapters/ch1.docx");

    // <= 64 chapters cap enforced.
    let mut cap_session = new_confined_template_session(&work_dir, &work_dir);
    for idx in 0..rocx_store::master_doc::MAX_MASTER_SUBDOCS {
        exec_cmd(
            &mut cap_session,
            "master.insertSubDocument",
            json!({ "targetPath": format!("ch_{idx}.docx") }),
        )
        .expect("within 64 cap");
    }
    assert!(
        exec_cmd(
            &mut cap_session,
            "master.insertSubDocument",
            json!({ "targetPath": "ch_64.docx" }),
        )
        .is_err(),
        "65th subdocument must reject"
    );

    // ReadOnly protection blocks mutating M17 commands cleanly.
    let _ = read_dir;
    exec_cmd(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .expect("readOnly");
    for (cmd_id, params) in [
        ("layout.lineNumbers", json!({ "mode": "continuous" })),
        ("paragraph.suppressLineNumbers", json!({ "suppress": true })),
        ("list.multilevel", json!({ "preset": "decimalOutline" })),
        (
            "insert.caption",
            json!({ "label": "Figure", "text": "Locked" }),
        ),
        ("fields.updateAll", json!({})),
        ("bibliography.setStyle", json!({ "style": "apa" })),
        (
            "master.insertSubDocument",
            json!({ "targetPath": "ch1.docx" }),
        ),
    ] {
        let err = exec_cmd(&mut session, cmd_id, params).expect_err("readOnly must reject");
        assert_eq!(
            err.control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected
        );
    }
    assert_package_valid(&session, "m17 bibliography master and readonly");
}

#[test]
fn m17_commands_registered_roundtrip_and_survive_hostile_sandbox_bounds() {
    const M17_COMMANDS: &[&str] = &[
        "headerFooter.state",
        "insert.headerFooter",
        "layout.lineNumbers",
        "paragraph.suppressLineNumbers",
        "table.formula",
        "table.refreshFormulas",
        "table.sort",
        "table.convertTextToTable",
        "table.convertTableToText",
        "list.multilevel",
        "list.chapterNumbering",
        "list.restartNumbering",
        "list.continueNumbering",
        "list.setNumberingValue",
        "list.listStyles",
        "insert.caption",
        "insert.tableOfFigures",
        "insert.crossReference",
        "doc.crossReferenceTargets",
        "insert.markTcEntry",
        "insert.markIndexEntry",
        "insert.index",
        "index.applyConcordance",
        "fields.updateAll",
        "bibliography.listSources",
        "bibliography.upsertSource",
        "bibliography.deleteSource",
        "bibliography.setStyle",
        "bibliography.insertCitation",
        "bibliography.insertBibliography",
        "bibliography.updateBibliography",
        "master.listSubDocuments",
        "master.insertSubDocument",
        "master.removeSubDocument",
        "master.reorderSubDocuments",
        "master.unlinkSubDocument",
        "master.compileBook",
    ];

    let start = Instant::now();
    let root = TempDirGuard::new("m17");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    fs::create_dir_all(&read_dir).expect("create read dir");
    fs::create_dir_all(&write_dir).expect("create write dir");

    let registry = CommandRegistry::default_builtin();
    let payloads = build_m17_hostile_payloads();

    for &cmd_id in M17_COMMANDS {
        let meta = registry.meta(cmd_id).unwrap_or_else(|| {
            panic!("M17 command `{cmd_id}` must be registered in builtin_registry")
        });
        assert_hostile_command_sweep(meta, &payloads, &read_dir, &write_dir);

        let mut session = new_confined_emoji_session(read_dir.clone(), write_dir.clone());
        let cmd = CommandId::new(cmd_id).expect("valid CommandId");
        for payload in &payloads {
            if let Err(err) =
                session.execute_command(CommandRequest::new(cmd.clone(), payload.clone()))
            {
                let _ = err.control_error_code();
                let _ = err.disabled_reason_key();
            }
            assert_package_valid(&session, cmd_id);
        }
    }

    assert_m17_hf_and_line_numbers(&read_dir, &write_dir);
    assert_m17_table_formula_and_sort(&read_dir, &write_dir);
    assert_m17_lists_captions_xref_index(&read_dir, &write_dir);
    assert_m17_bibliography_master_and_readonly(&read_dir, &write_dir);

    assert!(
        start.elapsed().as_secs_f64() < 10.0,
        "M17 hostile fuzz exceeded budget: {:?}",
        start.elapsed()
    );
}

fn build_m18_hostile_payloads() -> Vec<Value> {
    let mut payloads = hostile_object_payloads();
    payloads.extend([
        json!({ "unknownParam": true }),
        json!({ "colorMode": "bogus", "gamma": f64::NAN, "brightness": 9999 }),
        json!({ "preset": "custom", "targetPpi": 9999, "jpegQuality": 1 }),
        json!({ "preset": "bogusShape", "fillHex": "ZZZZZZ", "widthEmu": -5 }),
        json!({ "sourceDrawingId": u64::MAX, "targetDrawingId": 0 }),
        json!({ "layout": "unknownLayout", "palette": "unknownPalette", "nodes": "bad" }),
        json!({ "latex": "\\frac{1}{", "ommlXml": "<m:oMath/>" }),
        json!({ "symbology": "ean13", "payload": "not-ean13", "fgHex": "badhex" }),
        json!({ "path": r"\\evil-server\share\payload.pdf", "outputPath": "../escape.pdf" }),
        json!({ "filename": "malware.exe", "bytesBase64": "TVqQAAMAAAA=" }),
        json!({ "url": "javascript:alert(1)" }),
        json!({ "kind": "signatureLine", "tabIndex": -1, "validation": { "rule": "regex", "pattern": "(" } }),
    ]);
    payloads
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn png_chunk(tag: &[u8; 4], data: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    let mut crc_buf = Vec::with_capacity(4 + data.len());
    crc_buf.extend_from_slice(tag);
    crc_buf.extend_from_slice(data);
    out.extend_from_slice(&crc32_ieee(&crc_buf).to_be_bytes());
}

fn crafted_png_bomb_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    png_chunk(b"IHDR", &ihdr, &mut out);
    // Minimal zlib-wrapped empty deflate block + IEND so image readers parse IHDR cleanly.
    png_chunk(
        b"IDAT",
        &[0x78, 0x9C, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01],
        &mut out,
    );
    png_chunk(b"IEND", &[], &mut out);
    out
}

fn assert_m18_image_and_shape_bounds(read_dir: &Path, write_dir: &Path) {
    let mut session = new_confined_template_session(read_dir, write_dir);

    // Valid image effects + compression roundtrip.
    let img = exec_cmd(
        &mut session,
        "image.insert",
        json!({
            "bytesBase64": base64::engine::general_purpose::STANDARD.encode(tiny_valid_png()),
            "contentType": "image/png",
            "widthEmu": 914_400,
            "heightEmu": 914_400
        }),
    )
    .expect("insert tiny png");
    let img_id = img.data["drawingId"].as_u64().expect("img drawingId");
    let fx = exec_cmd(
        &mut session,
        "image.effects",
        json!({ "drawingId": img_id, "colorMode": "sepia", "brightness": 10, "gamma": 1.2 }),
    )
    .expect("image.effects sepia");
    assert_eq!(fx.data["colorMode"], json!("sepia"));
    assert_eq!(fx.data["isIdentity"], json!(false));
    let reset = exec_cmd(
        &mut session,
        "image.effects",
        json!({ "drawingId": img_id, "reset": true }),
    )
    .expect("image.effects reset");
    assert_eq!(reset.data["isIdentity"], json!(true));
    exec_cmd(
        &mut session,
        "image.compress",
        json!({ "drawingId": img_id, "preset": "email96", "jpegQuality": 75, "format": "jpeg" }),
    )
    .expect("image.compress");

    // Image bomb compression (10000x10000 PNG IHDR > 16.7M pixels) must fail cleanly.
    let bomb = exec_cmd(
        &mut session,
        "image.insert",
        json!({
            "bytesBase64": base64::engine::general_purpose::STANDARD.encode(crafted_png_bomb_bytes(10_000, 10_000)),
            "contentType": "image/png",
            "widthEmu": 914_400,
            "heightEmu": 914_400
        }),
    )
    .expect("insert bomb header png");
    let bomb_id = bomb.data["drawingId"].as_u64().expect("bomb drawingId");
    assert!(
        exec_cmd(
            &mut session,
            "image.compress",
            json!({ "drawingId": bomb_id, "preset": "email96" }),
        )
        .is_err(),
        "image bomb compression must fail cleanly without OOM"
    );

    // Shape + linked textbox roundtrip + cycle + >32 chain cap.
    let shape = exec_cmd(
        &mut session,
        "insert.shape",
        json!({ "preset": "star5", "fillHex": "#FFCC00", "strokeHex": "#1F4E79" }),
    )
    .expect("insert.shape");
    let shape_id = shape.data["drawingId"].as_u64().expect("shape id");
    exec_cmd(
        &mut session,
        "shape.style",
        json!({ "drawingId": shape_id, "strokeDash": "dash" }),
    )
    .expect("shape.style");
    let insp = exec_cmd(
        &mut session,
        "shape.inspect",
        json!({ "drawingId": shape_id }),
    )
    .expect("shape.inspect");
    assert_eq!(insp.data["preset"], json!("star5"));

    let mut box_ids = Vec::with_capacity(33);
    for idx in 0..33 {
        let tb = exec_cmd(
            &mut session,
            "insert.textBox",
            json!({ "text": format!("Box {idx}"), "widthEmu": 457_200, "heightEmu": 228_600 }),
        )
        .expect("insert.textBox");
        box_ids.push(tb.data["drawingId"].as_u64().expect("tb id"));
    }
    exec_cmd(
        &mut session,
        "shape.setText",
        json!({ "drawingId": box_ids[0], "text": "Chain head text" }),
    )
    .expect("shape.setText");
    assert!(
        exec_cmd(
            &mut session,
            "shape.linkTextBox",
            json!({ "sourceDrawingId": box_ids[0], "targetDrawingId": box_ids[0] }),
        )
        .is_err(),
        "self-link textbox must reject"
    );
    for pair in box_ids[..32].windows(2) {
        exec_cmd(
            &mut session,
            "shape.linkTextBox",
            json!({ "sourceDrawingId": pair[0], "targetDrawingId": pair[1] }),
        )
        .expect("link within 32 chain");
    }
    assert!(
        exec_cmd(
            &mut session,
            "shape.linkTextBox",
            json!({ "sourceDrawingId": box_ids[1], "targetDrawingId": box_ids[0] }),
        )
        .is_err(),
        "textbox cycle B -> A must reject"
    );
    assert!(
        exec_cmd(
            &mut session,
            "shape.linkTextBox",
            json!({ "sourceDrawingId": box_ids[31], "targetDrawingId": box_ids[32] }),
        )
        .is_err(),
        "33rd textbox link (> MAX_LINKED_TEXTBOX_CHAIN=32) must reject"
    );
    exec_cmd(
        &mut session,
        "shape.unlinkTextBox",
        json!({ "drawingId": box_ids[31] }),
    )
    .expect("shape.unlinkTextBox");
    assert_package_valid(&session, "m18 image and shape bounds");
}

fn build_deep_smartart_node(depth: usize) -> Value {
    if depth <= 1 {
        json!({ "id": format!("d{depth}"), "label": "Leaf" })
    } else {
        json!({
            "id": format!("d{depth}"),
            "label": "Branch",
            "children": [build_deep_smartart_node(depth - 1)]
        })
    }
}

fn assert_m18_smartart_equation_barcode_bounds(read_dir: &Path, write_dir: &Path) {
    let mut session = new_confined_template_session(read_dir, write_dir);

    // SmartArt roundtrip + oversized/duplicate/deep rejection + cyclic cxnLst guard.
    let sa = exec_cmd(
        &mut session,
        "insert.smartArt",
        json!({
            "layout": "basicProcess",
            "palette": "colorful",
            "nodes": [{ "id": "a", "label": "One" }, { "id": "b", "label": "Two" }]
        }),
    )
    .expect("insert.smartArt");
    let sa_id = sa.data["drawingId"].as_u64().expect("sa drawingId");
    exec_cmd(
        &mut session,
        "smartArt.update",
        json!({ "drawingId": sa_id, "layout": "hierarchy", "palette": "highContrast" }),
    )
    .expect("smartArt.update");
    assert_eq!(
        exec_cmd(
            &mut session,
            "smartArt.inspect",
            json!({ "drawingId": sa_id })
        )
        .expect("smartArt.inspect")
        .data["layout"],
        json!("hierarchy")
    );

    let too_many_nodes: Vec<Value> = (0..=rocx_store::MAX_SMARTART_NODES)
        .map(|i| json!({ "id": format!("n{i}"), "label": format!("Node {i}") }))
        .collect();
    for bad_sa in [
        json!({ "nodes": too_many_nodes }),
        json!({ "nodes": [build_deep_smartart_node(rocx_store::MAX_SMARTART_DEPTH + 1)] }),
        json!({ "nodes": [{ "id": "dup", "label": "A" }, { "id": "dup", "label": "B" }] }),
        json!({ "nodes": [{ "id": "x", "label": "L".repeat(rocx_store::MAX_SMARTART_LABEL_CHARS + 1) }] }),
    ] {
        assert!(
            exec_cmd(&mut session, "insert.smartArt", bad_sa).is_err(),
            "oversized/invalid SmartArt must reject"
        );
    }

    // Raw cyclic dgm:cxnLst XML in SmartArt data part must never loop infinitely.
    let cyclic_data = format!(
        r#"<dgm:dataModel xmlns:dgm="{}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><dgm:ptLst><dgm:pt modelId="doc" type="doc"/><dgm:pt modelId="n1"><dgm:t><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>A</a:t></a:r></a:p></dgm:t></dgm:pt><dgm:pt modelId="n2"><dgm:t><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>B</a:t></a:r></a:p></dgm:t></dgm:pt></dgm:ptLst><dgm:cxnLst><dgm:cxn modelId="c0" type="parOf" srcId="doc" destId="n1" srcOrd="0"/><dgm:cxn modelId="c1" type="parOf" srcId="n1" destId="n2" srcOrd="0"/><dgm:cxn modelId="c2" type="parOf" srcId="n2" destId="n1" srcOrd="0"/></dgm:cxnLst></dgm:dataModel>"#,
        rocx_store::DGM_NS
    );
    let cyc_raw = rocx_store::xml::read_xml_bounded(
        cyclic_data.as_bytes(),
        &rocx_contracts::ResourceLimits::DEFAULT,
    )
    .expect("parse cycle");
    assert_eq!(cyc_raw.local_name.as_ref(), "dataModel");
    let mut cyc_pkg = session.package().clone();
    let data_part_id = cyc_pkg
        .parts()
        .keys()
        .find(|p| p.as_str().starts_with("word/diagrams/data"))
        .expect("diagram data part")
        .clone();
    let mut cyc_warnings = rocx_store::WarningCollector::new(8);
    let cyc_part = rocx_store::tree::build_ooxml_part(
        data_part_id,
        rocx_store::CONTENT_TYPE_DIAGRAM_DATA,
        &cyc_raw,
        &mut cyc_warnings,
    )
    .expect("build cyclic part");
    rocx_store::ensure_part(&mut cyc_pkg, cyc_part).expect("replace cyclic data part");
    let main_pid = cyc_pkg.main_part_id().clone();
    let cyclic_spec =
        rocx_store::read_smartart_spec(&cyc_pkg, &main_pid, rocx_contracts::NodeId(sa_id))
            .expect("cycle-safe read_smartart_spec terminates");
    assert!(cyclic_spec.nodes.len() <= rocx_store::MAX_SMARTART_NODES);

    // Equation roundtrip + pathological LaTeX depth/length rejections.
    let eq = exec_cmd(
        &mut session,
        "insert.equation",
        json!({ "latex": r"\frac{x^2}{y+1}", "display": true }),
    )
    .expect("insert.equation");
    let eq_id = eq.data["equationId"].as_u64().expect("eqId");
    let eq_insp = exec_cmd(
        &mut session,
        "equation.inspect",
        json!({ "equationId": eq_id }),
    )
    .expect("equation.inspect");
    assert!(
        eq_insp.data["latex"]
            .as_str()
            .is_some_and(|s| s.contains("frac"))
    );
    exec_cmd(
        &mut session,
        "equation.update",
        json!({ "equationId": eq_id, "linearText": "a/b + c" }),
    )
    .expect("equation.update");

    let over_len = "x+".repeat(rocx_store::MAX_LATEX_LEN / 2 + 10);
    let deep_frac = format!(
        "{}x{}",
        "\\frac{1}{".repeat(rocx_store::MAX_LATEX_DEPTH + 4),
        "}".repeat(rocx_store::MAX_LATEX_DEPTH + 4)
    );
    let too_many_nodes = "a+".repeat(rocx_store::MAX_LATEX_NODES + 20);
    for bad_latex in [&over_len, &deep_frac, &too_many_nodes, "{unclosed"] {
        assert!(
            exec_cmd(
                &mut session,
                "insert.equation",
                json!({ "latex": bad_latex }),
            )
            .is_err(),
            "pathological LaTeX must reject"
        );
        assert!(
            exec_cmd(
                &mut session,
                "equation.update",
                json!({ "equationId": eq_id, "latex": bad_latex }),
            )
            .is_err(),
            "pathological LaTeX update must reject"
        );
    }
    exec_cmd(
        &mut session,
        "insert.removeEquation",
        json!({ "equationId": eq_id }),
    )
    .expect("insert.removeEquation");

    // Barcode roundtrip + invalid EAN-13 + oversized QR rejections.
    let bc = exec_cmd(
        &mut session,
        "insert.barcode",
        json!({ "symbology": "qrCode", "payload": "https://rocx.example" }),
    )
    .expect("insert.barcode");
    let bc_id = bc.data["drawingId"].as_u64().expect("bc id");
    exec_cmd(
        &mut session,
        "barcode.update",
        json!({ "drawingId": bc_id, "symbology": "code128", "payload": "CODE-128", "showHumanText": true }),
    )
    .expect("barcode.update");
    assert_eq!(
        exec_cmd(
            &mut session,
            "barcode.inspect",
            json!({ "drawingId": bc_id })
        )
        .expect("barcode.inspect")
        .data["symbology"],
        json!("code128")
    );
    for bad_bc in [
        json!({ "symbology": "ean13", "payload": "4006381333930" }),
        json!({ "symbology": "ean13", "payload": "12345" }),
        json!({ "symbology": "ean13", "payload": "400638133393A" }),
        json!({ "symbology": "qrCode", "payload": "Q".repeat(4_000) }),
        json!({ "symbology": "qrCode", "payload": "" }),
        json!({ "symbology": "qrCode", "payload": "OK", "fgHex": "ZZZZZZ" }),
    ] {
        assert!(
            exec_cmd(&mut session, "insert.barcode", bad_bc.clone()).is_err(),
            "invalid barcode {bad_bc} must reject"
        );
        let mut update_payload = bad_bc.clone();
        update_payload
            .as_object_mut()
            .expect("bad_bc object")
            .insert("drawingId".to_owned(), json!(bc_id));
        assert!(
            exec_cmd(&mut session, "barcode.update", update_payload).is_err(),
            "invalid barcode update `{bad_bc}` must reject"
        );
    }
    assert_package_valid(&session, "m18 smartart equation barcode bounds");
}

fn assert_m18_media_ole_sandbox_and_magic_bounds(read_dir: &Path, write_dir: &Path) {
    let outside_dir = write_dir.parent().expect("root").join("outside_m18");
    fs::create_dir_all(&outside_dir).expect("outside_m18");
    let pdf_in = read_dir.join("spec.pdf");
    let mp4_in = read_dir.join("clip.mp4");
    let outside_pdf = outside_dir.join("secret.pdf");
    let exe_in = read_dir.join("evil.exe");
    let ps1_in = read_dir.join("evil.ps1");
    let disguised_pdf = read_dir.join("disguised.pdf");
    let pdf_bytes = b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n";
    let mp4_bytes = b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom";
    fs::write(&pdf_in, pdf_bytes).unwrap();
    fs::write(&mp4_in, mp4_bytes).unwrap();
    fs::write(&outside_pdf, pdf_bytes).unwrap();
    fs::write(&exe_in, b"MZ\x90\x00\x03\x00").unwrap();
    fs::write(&ps1_in, b"Write-Host 'pwn'").unwrap();
    fs::write(&disguised_pdf, b"MZ\x90\x00disguised_pe_payload").unwrap();

    create_dir_junction(&outside_dir, &read_dir.join("junc_m18"));
    create_dir_junction(&outside_dir, &write_dir.join("junc_m18"));

    let mut session = new_confined_template_session(read_dir, write_dir);
    let ole = exec_cmd(
        &mut session,
        "insert.oleObject",
        json!({ "path": pdf_in.to_string_lossy() }),
    )
    .expect("valid insert.oleObject");
    let ole_id = ole.data["nodeId"].as_u64().expect("ole nodeId");
    let media = exec_cmd(
        &mut session,
        "insert.media",
        json!({ "path": mp4_in.to_string_lossy(), "label": "Demo" }),
    )
    .expect("valid insert.media");
    let media_id = media.data["nodeId"].as_u64().expect("media nodeId");
    let out_pdf = write_dir.join("extracted.pdf");
    exec_cmd(
        &mut session,
        "media.extract",
        json!({ "nodeId": ole_id, "outputPath": out_pdf.to_string_lossy() }),
    )
    .expect("valid media.extract");
    assert_eq!(fs::read(&out_pdf).unwrap(), pdf_bytes);
    assert!(exec_cmd(&mut session, "media.inspect", json!({ "nodeId": media_id })).is_ok());

    // Blocked extensions (.exe / .ps1) & disguised executable magic bytes.
    for (filename, bytes) in [
        ("payload.exe", b"not_even_mz".as_slice()),
        ("script.ps1", b"echo 1".as_slice()),
        ("script.bat", b"@echo off".as_slice()),
        ("invoice.pdf", b"MZ\x90\x00fake_pdf".as_slice()),
        ("report.docx", b"\x7FELFfake_elf".as_slice()),
        ("notes.txt", b"#!/bin/sh\nid\n".as_slice()),
    ] {
        assert!(
            exec_cmd(
                &mut session,
                "insert.oleObject",
                json!({
                    "filename": filename,
                    "bytesBase64": base64::engine::general_purpose::STANDARD.encode(bytes),
                }),
            )
            .is_err(),
            "insert.oleObject must reject `{filename}`"
        );
    }
    for bad_file in [&exe_in, &ps1_in, &disguised_pdf] {
        assert!(
            exec_cmd(
                &mut session,
                "insert.oleObject",
                json!({ "path": bad_file.to_string_lossy() }),
            )
            .is_err(),
            "insert.oleObject must reject `{}`",
            bad_file.display()
        );
    }
    assert!(
        exec_cmd(
            &mut session,
            "insert.media",
            json!({
                "filename": "fake.mp4",
                "bytesBase64": base64::engine::general_purpose::STANDARD.encode(b"\x7FELFexecutable"),
            }),
        )
        .is_err(),
        "disguised ELF media must reject"
    );

    // Unsafe media URLs rejected.
    for bad_url in [
        "javascript:alert(1)",
        "JAVASCRIPT:alert(1)",
        "data:text/html,<script>alert(1)</script>",
        "file:///etc/passwd",
        "vbscript:msgbox(1)",
    ] {
        assert!(
            exec_cmd(&mut session, "insert.media", json!({ "url": bad_url })).is_err(),
            "insert.media must reject unsafe url `{bad_url}`"
        );
    }

    // UNC, .. traversal, outside root, junction, and symlink paths on media.extract.
    let mut hostile_extracts = vec![
        r"\\evil-server\share\out.pdf".to_owned(),
        format!("{}\\..\\outside_m18\\escape.pdf", write_dir.display()),
        outside_dir
            .join("escape.pdf")
            .to_string_lossy()
            .into_owned(),
        write_dir
            .join("junc_m18")
            .join("escape.pdf")
            .to_string_lossy()
            .into_owned(),
    ];
    let sym_out = write_dir.join("sym_extract.pdf");
    if try_create_file_symlink(&outside_pdf, &sym_out) {
        hostile_extracts.push(sym_out.to_string_lossy().into_owned());
    }
    for bad_out in hostile_extracts {
        assert!(
            matches!(
                exec_cmd(
                    &mut session,
                    "media.extract",
                    json!({ "nodeId": ole_id, "outputPath": bad_out }),
                ),
                Err(CommandError::SandboxViolation(_))
            ),
            "media.extract must reject `{bad_out}` with SandboxViolation"
        );
    }
    exec_cmd(&mut session, "media.remove", json!({ "nodeId": media_id })).expect("media.remove");
    assert_package_valid(&session, "m18 media ole sandbox");
}

fn assert_m18_forms_redos_locks_and_signature_rejection(read_dir: &Path, write_dir: &Path) {
    let mut session = new_confined_template_session(read_dir, write_dir);

    // 1. ReDoS bounds: >256B pattern, >2048B input, nested quantifiers linear-time, depth/repeat limits.
    assert!(
        exec_cmd(
            &mut session,
            "insert.contentControl",
            json!({
                "kind": "plainText",
                "validation": { "rule": "regex", "pattern": "a".repeat(257) }
            }),
        )
        .is_err(),
        ">256B form regex pattern must reject"
    );
    assert!(
        exec_cmd(
            &mut session,
            "insert.contentControl",
            json!({
                "kind": "plainText",
                "validation": { "rule": "regex", "pattern": "^(a+)+b$" }
            }),
        )
        .is_ok()
    );
    let nested_id = exec_cmd(&mut session, "form.listControls", json!({}))
        .expect("listControls")
        .data["controls"][0]["sdtId"]
        .as_u64()
        .expect("nested regex sdtId");
    // Input > 2048B rejected on validation / value check; linear Thompson NFA finishes < 100ms on 1500-char non-matching input.
    let redos_start = Instant::now();
    exec_cmd(
        &mut session,
        "insert.setContentControlValue",
        json!({ "sdtId": nested_id, "value": format!("{}c", "a".repeat(1500)) }),
    )
    .expect("set non-matching redos probe text");
    let redos_val = exec_cmd(&mut session, "form.validateAll", json!({})).expect("validateAll");
    assert_eq!(redos_val.data["valid"], json!(false));
    assert!(
        redos_start.elapsed().as_secs_f64() < 0.25,
        "Thompson NFA validation must stay linear without ReDoS hang"
    );

    exec_cmd(
        &mut session,
        "insert.setContentControlValue",
        json!({ "sdtId": nested_id, "value": "x".repeat(2049) }),
    )
    .expect("set >2048B text");
    let over_input_val =
        exec_cmd(&mut session, "form.validateAll", json!({})).expect("validateAll >2048B");
    assert_eq!(over_input_val.data["valid"], json!(false));

    for bad_regex in [
        "a{1,257}".to_owned(),
        format!("{}a{}", "(".repeat(40), ")".repeat(40)),
    ] {
        assert!(
            exec_cmd(
                &mut session,
                "insert.contentControl",
                json!({
                    "kind": "plainText",
                    "validation": { "rule": "regex", "pattern": bad_regex }
                }),
            )
            .is_err(),
            "pathological regex `{bad_regex}` must reject at insert.contentControl"
        );
        assert!(
            exec_cmd(
                &mut session,
                "form.setProperties",
                json!({
                    "sdtId": nested_id,
                    "validation": { "rule": "regex", "pattern": bad_regex }
                }),
            )
            .is_err(),
            "pathological regex `{bad_regex}` must reject at form.setProperties"
        );
    }

    // 2. Locked SDT edits (ContentLocked, SdtContentLocked, DocumentProtected).
    let locked_c = exec_cmd(
        &mut session,
        "insert.contentControl",
        json!({ "kind": "plainText", "lock": "contentLocked", "inline": false }),
    )
    .expect("insert contentLocked")
    .data["sdtId"]
        .as_u64()
        .unwrap();
    let locked_sc = exec_cmd(
        &mut session,
        "insert.contentControl",
        json!({ "kind": "checkbox", "lock": "sdtContentLocked", "inline": false }),
    )
    .expect("insert sdtContentLocked")
    .data["sdtId"]
        .as_u64()
        .unwrap();

    for (cmd_id, params) in [
        (
            "insert.setContentControlValue",
            json!({ "sdtId": locked_c, "value": "Blocked" }),
        ),
        (
            "insert.setContentControlValue",
            json!({ "sdtId": locked_sc, "checked": true }),
        ),
        ("form.toggleCheckbox", json!({ "sdtId": locked_sc })),
        ("form.removeControl", json!({ "sdtId": locked_sc })),
    ] {
        let err = exec_cmd(&mut session, cmd_id, params).expect_err("locked SDT must reject");
        assert_eq!(
            err.control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected,
            "locked SDT op `{cmd_id}` must reject cleanly: {err:?}"
        );
    }

    // 3. Digital signature field rejection.
    for sig_kind in ["signatureLine", "signature"] {
        assert_eq!(
            exec_cmd(
                &mut session,
                "insert.contentControl",
                json!({ "kind": sig_kind }),
            )
            .expect_err("signature SDT must reject")
            .control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected
        );
    }
    let sig_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:sdt><w:sdtPr><w:signatureLine w:id="{{00000000-0000-0000-0000-000000000001}}"/></w:sdtPr><w:sdtContent><w:r><w:t>Sig</w:t></w:r></w:sdtContent></w:sdt></w:p></w:body></w:document>"#
    );
    let sig_ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_STYLES,
        rocx_store::CONTENT_TYPE_SETTINGS
    );
    let sig_root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT
    );
    let sig_doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS
    );
    let sig_styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let sig_settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let sig_zip = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), sig_ct.as_bytes()),
        ("_rels/.rels".to_owned(), sig_root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            sig_doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), sig_doc.as_bytes()),
        ("word/styles.xml".to_owned(), sig_styles.as_bytes()),
        ("word/settings.xml".to_owned(), sig_settings.as_bytes()),
    ])
    .expect("sig zip");
    let sig_pkg = OoxmlPackage::from_bytes(&sig_zip, &rocx_contracts::ResourceLimits::DEFAULT)
        .expect("sig pkg")
        .0;
    let sig_sdt_id = sig_pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .flat_map(|b| b.children.iter().filter_map(|n| n.as_element()))
        .flat_map(|p| p.children.iter().filter_map(|n| n.as_element()))
        .find(|el| el.is_wml("sdt"))
        .expect("signature sdt id")
        .id
        .0;
    let mut sig_sess =
        EditorSession::from_package(sig_pkg, None, SessionConfig::default()).expect("sig sess");
    assert_eq!(
        exec_cmd(&mut sig_sess, "form.listControls", json!({}))
            .expect("listControls")
            .data["controls"]
            .as_array()
            .unwrap()
            .len(),
        0,
        "signature SDT must not be exposed as an editable form control"
    );
    for (cmd_id, params) in [
        ("form.toggleCheckbox", json!({ "sdtId": sig_sdt_id })),
        (
            "form.setProperties",
            json!({ "sdtId": sig_sdt_id, "alias": "Hack" }),
        ),
        (
            "insert.setContentControlValue",
            json!({ "sdtId": sig_sdt_id, "value": "Hack" }),
        ),
        ("form.removeControl", json!({ "sdtId": sig_sdt_id })),
    ] {
        assert_eq!(
            exec_cmd(&mut sig_sess, cmd_id, params)
                .expect_err("signature SDT mutation must reject")
                .control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected
        );
    }

    // 4. ReadOnly & Forms DocumentProtection enforcement on M18 commands.
    let unlocked_chk = exec_cmd(
        &mut session,
        "insert.contentControl",
        json!({ "kind": "checkbox", "checked": false, "inline": false }),
    )
    .expect("unlocked checkbox")
    .data["sdtId"]
        .as_u64()
        .unwrap();

    exec_cmd(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "forms", "enforced": true }),
    )
    .expect("forms protection");
    assert_eq!(
        exec_cmd(
            &mut session,
            "form.toggleCheckbox",
            json!({ "sdtId": unlocked_chk }),
        )
        .expect("unlocked checkbox allowed under Forms protection")
        .data["checked"],
        json!(true)
    );
    for (cmd_id, params) in [
        ("insert.shape", json!({ "preset": "rect" })),
        ("insert.contentControl", json!({ "kind": "plainText" })),
        ("form.removeControl", json!({ "sdtId": unlocked_chk })),
    ] {
        let err = exec_cmd(&mut session, cmd_id, params).expect_err("Forms protection rejects");
        assert_eq!(
            err.control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected
        );
    }

    exec_cmd(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .expect("readOnly protection");
    for (cmd_id, params) in [
        ("insert.smartArt", json!({})),
        ("insert.equation", json!({ "latex": "x" })),
        ("insert.barcode", json!({ "payload": "123" })),
        (
            "insert.oleObject",
            json!({ "filename": "a.txt", "bytesBase64": "YQ==" }),
        ),
        (
            "insert.media",
            json!({ "url": "https://example.org/a.mp4" }),
        ),
        ("form.toggleCheckbox", json!({ "sdtId": unlocked_chk })),
    ] {
        let err = exec_cmd(&mut session, cmd_id, params).expect_err("readOnly rejects");
        assert_eq!(
            err.control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected
        );
    }
    assert_package_valid(&session, "m18 forms redos locks protection");
}

#[test]
fn m18_commands_registered_roundtrip_and_survive_hostile_sandbox_bounds() {
    const M18_COMMANDS: &[&str] = &[
        "image.effects",
        "image.compress",
        "insert.shape",
        "insert.textBox",
        "shape.style",
        "shape.setText",
        "shape.linkTextBox",
        "shape.unlinkTextBox",
        "shape.inspect",
        "insert.smartArt",
        "smartArt.update",
        "smartArt.inspect",
        "insert.equation",
        "insert.removeEquation",
        "equation.update",
        "equation.inspect",
        "insert.barcode",
        "barcode.update",
        "barcode.inspect",
        "insert.oleObject",
        "insert.media",
        "media.extract",
        "media.remove",
        "media.update",
        "media.inspect",
        "insert.contentControl",
        "insert.setContentControlValue",
        "form.setProperties",
        "form.removeControl",
        "form.toggleCheckbox",
        "form.listControls",
        "form.validateAll",
        "form.nextField",
        "form.prevField",
        "form.designMode",
        "insert.legacyCheckbox",
        "insert.legacyDropdown",
        "insert.legacyTextDefault",
    ];

    let start = Instant::now();
    let root = TempDirGuard::new("m18");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    fs::create_dir_all(&read_dir).expect("create read dir");
    fs::create_dir_all(&write_dir).expect("create write dir");

    let registry = CommandRegistry::default_builtin();
    let payloads = build_m18_hostile_payloads();

    for &cmd_id in M18_COMMANDS {
        let meta = registry.meta(cmd_id).unwrap_or_else(|| {
            panic!("M18 command `{cmd_id}` must be registered in builtin_registry")
        });
        assert_hostile_command_sweep(meta, &payloads, &read_dir, &write_dir);

        let mut session = new_confined_emoji_session(read_dir.clone(), write_dir.clone());
        let cmd = CommandId::new(cmd_id).expect("valid CommandId");
        for payload in &payloads {
            if let Err(err) =
                session.execute_command(CommandRequest::new(cmd.clone(), payload.clone()))
            {
                let _ = err.control_error_code();
                let _ = err.disabled_reason_key();
            }
            assert_package_valid(&session, cmd_id);
        }
    }

    assert_m18_image_and_shape_bounds(&read_dir, &write_dir);
    assert_m18_smartart_equation_barcode_bounds(&read_dir, &write_dir);
    assert_m18_media_ole_sandbox_and_magic_bounds(&read_dir, &write_dir);
    assert_m18_forms_redos_locks_and_signature_rejection(&read_dir, &write_dir);

    assert!(
        start.elapsed().as_secs_f64() < 15.0,
        "M18 hostile fuzz exceeded budget: {:?}",
        start.elapsed()
    );
}

fn build_m19_hostile_payloads() -> Vec<Value> {
    let mut payloads = hostile_object_payloads();
    payloads.extend([
        json!({ "unknownField": true }),
        json!({ "language": "bad!", "affText": "SET UTF-8\n", "dicText": "1\nx\n" }),
        json!({ "language": "sv-SE", "affPath": "../outside/evil.aff", "dicPath": r"\\evil\share\evil.dic" }),
        json!({ "language": "sv-SE", "affPath": "a.aff", "dicText": "1\nx\n" }),
        json!({ "word": "   " }),
        json!({ "ruleId": "" }),
        json!({ "disabledRules": "notArray", "languageTool": { "enabled": true, "endpoint": "http://169.254.169.254/v2/check", "allowRemote": false } }),
        json!({ "languageTool": { "enabled": true, "endpoint": "file:///etc/passwd", "allowRemote": true } }),
        json!({ "paragraphId": 999_999, "endpoint": "http://169.254.169.254/v2/check" }),
        json!({ "autoHyphenation": true, "minWordLength": 99, "acrossPageRule": "bogus", "wordSpacing": { "minPct": 95, "desiredPct": 90, "maxPct": 120 } }),
        json!({ "synonym": "glad", "start": 10, "end": 2 }),
        json!({ "suppress": "notBool" }),
    ]);
    payloads
}

fn assert_m19_dictionary_bounds_and_roundtrip(read_dir: &Path, write_dir: &Path) {
    let outside_dir = read_dir.parent().expect("parent").join("outside_m19_dict");
    fs::create_dir_all(&outside_dir).expect("outside dict dir");
    let sv_aff = read_dir.join("sv-SE.aff");
    let sv_dic = read_dir.join("sv-SE.dic");
    fs::write(&sv_aff, "SET UTF-8\n").expect("sv aff");
    fs::write(&sv_dic, "1\nhej\n").expect("sv dic");
    let out_aff = outside_dir.join("evil.aff");
    let out_dic = outside_dir.join("evil.dic");
    fs::write(&out_aff, "SET UTF-8\n").expect("out aff");
    fs::write(&out_dic, "1\nevil\n").expect("out dic");
    let bad_utf8_aff = read_dir.join("bad_utf8.aff");
    fs::write(&bad_utf8_aff, [0xff, 0xfe, 0x00]).expect("bad utf8");
    let huge_disk_dic = read_dir.join("huge.dic");
    fs::write(
        &huge_disk_dic,
        vec![b'a'; rocx_proof::MAX_DICTIONARY_BYTES + 1],
    )
    .expect("huge dic");

    let junc_dir = read_dir.join("junc_dict");
    create_dir_junction(&outside_dir, &junc_dir);
    let sym_aff = read_dir.join("sym_evil.aff");
    let has_sym = try_create_file_symlink(&out_aff, &sym_aff);

    let mut session = new_confined_emoji_session(read_dir.to_path_buf(), write_dir.to_path_buf());
    let list0 = exec_cmd(&mut session, "proof.listDictionaries", json!({})).expect("list");
    assert_eq!(list0.data["packs"].as_array().unwrap().len(), 26);

    // Valid confined path install & bounded text install + removal + custom word CRUD.
    exec_cmd(
        &mut session,
        "proof.installDictionary",
        json!({ "language": "sv-SE", "affPath": sv_aff, "dicPath": sv_dic }),
    )
    .expect("install sv-SE");
    exec_cmd(
        &mut session,
        "proof.installDictionary",
        json!({ "language": "da-DK", "affText": "SET UTF-8\n", "dicText": "1\ntak\n" }),
    )
    .expect("install da-DK text");
    assert_eq!(
        exec_cmd(
            &mut session,
            "proof.removeDictionary",
            json!({ "language": "sv-SE" })
        )
        .expect("rm sv-SE")
        .data["removed"],
        json!(true)
    );
    assert_eq!(
        exec_cmd(
            &mut session,
            "proof.removeDictionary",
            json!({ "language": "da-DK" })
        )
        .expect("rm da-DK")
        .data["removed"],
        json!(true)
    );
    assert!(
        exec_cmd(
            &mut session,
            "proof.removeDictionary",
            json!({ "language": "en-US" })
        )
        .is_err()
    );

    exec_cmd(
        &mut session,
        "proof.addCustomWord",
        json!({ "word": "RocxM19" }),
    )
    .expect("add custom");
    assert_eq!(
        exec_cmd(&mut session, "proof.listCustomWords", json!({}))
            .unwrap()
            .data["words"],
        json!(["rocxm19"])
    );
    assert_eq!(
        exec_cmd(
            &mut session,
            "proof.removeCustomWord",
            json!({ "word": "RocxM19" })
        )
        .unwrap()
        .data["removed"],
        json!(true)
    );
    assert_eq!(
        exec_cmd(&mut session, "proof.listCustomWords", json!({}))
            .unwrap()
            .data["words"],
        json!([])
    );

    // Sandbox traversal, junction, symlink, outside, and UNC paths fail with Rejected.
    let mut sandbox_cases = vec![
        json!({ "language": "sv-SE", "affPath": "../outside_m19_dict/evil.aff", "dicPath": sv_dic }),
        json!({ "language": "sv-SE", "affPath": r"\\evil-server\share\evil.aff", "dicPath": sv_dic }),
        json!({ "language": "sv-SE", "affPath": out_aff, "dicPath": out_dic }),
        json!({ "language": "sv-SE", "affPath": junc_dir.join("evil.aff"), "dicPath": junc_dir.join("evil.dic") }),
    ];
    if has_sym {
        sandbox_cases.push(json!({ "language": "sv-SE", "affPath": sym_aff, "dicPath": sv_dic }));
    }
    for params in sandbox_cases {
        let err = exec_cmd(&mut session, "proof.installDictionary", params)
            .expect_err("sandbox dictionary install must reject");
        assert_eq!(
            err.control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected
        );
    }

    // Oversized, malformed UTF-8, mixed/empty inputs, and invalid BCP-47 tags fail cleanly.
    let half_plus = "a".repeat((rocx_proof::MAX_DICTIONARY_BYTES / 2) + 16);
    let oversized_text = "a".repeat(rocx_proof::MAX_DICTIONARY_BYTES + 1);
    for params in [
        json!({ "language": "sv-SE", "affPath": bad_utf8_aff, "dicPath": sv_dic }),
        json!({ "language": "sv-SE", "affPath": sv_aff, "dicPath": huge_disk_dic }),
        json!({ "language": "sv-SE", "affText": oversized_text, "dicText": "1\nx\n" }),
        json!({ "language": "sv-SE", "affText": half_plus, "dicText": half_plus }),
        json!({ "language": "sv-SE", "affText": " ", "dicText": "1\nx\n" }),
        json!({ "language": "und", "affText": "SET UTF-8\n", "dicText": "1\nx\n" }),
        json!({ "language": "en--US", "affText": "SET UTF-8\n", "dicText": "1\nx\n" }),
        json!({ "language": "bad!", "affText": "SET UTF-8\n", "dicText": "1\nx\n" }),
        json!({ "language": "a".repeat(65), "affText": "SET UTF-8\n", "dicText": "1\nx\n" }),
    ] {
        assert!(exec_cmd(&mut session, "proof.installDictionary", params).is_err());
    }
    assert_package_valid(&session, "m19 dictionary bounds");
}

fn assert_m19_grammar_languagetool_ssrf_bounds(read_dir: &Path, write_dir: &Path) {
    use std::io::{Read, Write};

    let mut session = new_confined_emoji_session(read_dir.to_path_buf(), write_dir.to_path_buf());
    let gc = exec_cmd(&mut session, "proof.getGrammarConfig", json!({})).expect("getGrammarConfig");
    assert_eq!(gc.data["rules"].as_array().unwrap().len(), 14);

    exec_cmd(&mut session, "edit.selectAll", json!({})).unwrap();
    exec_cmd(
        &mut session,
        "edit.insertText",
        json!({ "text": "The the Quick car." }),
    )
    .unwrap();
    let pid = session.store().body().index().paragraphs()[0];
    assert!(
        exec_cmd(&mut session, "proof.checkDocument", json!({}))
            .unwrap()
            .data["spans"]
            .as_array()
            .unwrap()
            .iter()
            .any(|sp| sp["code"] == "grammar.repeated_word")
    );
    exec_cmd(
        &mut session,
        "proof.ignoreRule",
        json!({ "ruleId": "grammar.repeated_word" }),
    )
    .expect("ignoreRule");
    assert!(
        !exec_cmd(&mut session, "proof.checkDocument", json!({}))
            .unwrap()
            .data["spans"]
            .as_array()
            .unwrap()
            .iter()
            .any(|sp| sp["code"] == "grammar.repeated_word")
    );

    // SSRF & malformed endpoints must fail closed with Rejected.
    for (endpoint, allow_remote) in [
        ("http://169.254.169.254/latest/meta-data", false),
        ("file:///etc/passwd", false),
        ("file:///etc/passwd", true),
        ("http://0.0.0.0:8081/v2/check", false),
        ("http://0.0.0.0:8081/v2/check", true),
        ("http://[::]:8081/v2/check", true),
        ("http://127.0.0.1:8081/v2/check\r\nX-Evil: 1", false),
        ("https://127.0.0.1:8081/v2/check", false),
        ("http://user:pass@127.0.0.1:8081/v2/check", false),
        ("http://2130706433:8081/v2/check", false),
    ] {
        let err = exec_cmd(
            &mut session,
            "proof.setGrammarConfig",
            json!({
                "languageTool": {
                    "enabled": true,
                    "endpoint": endpoint,
                    "allowRemote": allow_remote
                }
            }),
        )
        .expect_err("SSRF LanguageTool endpoint must reject");
        assert_eq!(
            err.control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected,
            "expected Rejected for {endpoint}"
        );
    }

    // Storing SSRF URL while disabled never dials out on proof.checkLanguageTool, and enabling fails closed.
    exec_cmd(
        &mut session,
        "proof.setGrammarConfig",
        json!({
            "languageTool": {
                "enabled": false,
                "endpoint": "http://169.254.169.254/v2/check",
                "allowRemote": false
            }
        }),
    )
    .expect("disabled config allowed without dial");
    let disabled_check =
        exec_cmd(&mut session, "proof.checkLanguageTool", json!({})).expect("disabled LT check");
    assert_eq!(disabled_check.data["enabled"], json!(false));
    assert_eq!(disabled_check.data["checkedParagraphs"], json!(0));
    assert!(
        exec_cmd(
            &mut session,
            "proof.checkLanguageTool",
            json!({ "endpoint": "http://169.254.169.254/v2/check" }),
        )
        .is_err()
    );
    assert_eq!(
        exec_cmd(
            &mut session,
            "proof.setGrammarConfig",
            json!({ "languageTool": { "enabled": true } }),
        )
        .expect_err("enabling SSRF URL must reject")
        .control_error_code(),
        rocx_contracts::ControlErrorCode::Rejected
    );

    // Loopback mock LT round-trip + graceful closed-port degradation.
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).expect("bind LT");
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let body = r#"{"matches":[{"message":"Loopback match","offset":0,"length":3,"replacements":[{"value":"The"}],"rule":{"id":"LT_M19","issueType":"grammar"}}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    exec_cmd(
        &mut session,
        "proof.setGrammarConfig",
        json!({
            "languageTool": {
                "enabled": true,
                "endpoint": format!("http://127.0.0.1:{port}/v2/check"),
                "allowRemote": false,
                "timeoutMs": 2000
            }
        }),
    )
    .expect("enable loopback LT");
    let lt_ok = exec_cmd(
        &mut session,
        "proof.checkLanguageTool",
        json!({ "paragraphId": pid.0 }),
    )
    .expect("checkLanguageTool loopback");
    let _ = handle.join();
    assert_eq!(lt_ok.data["matchCount"], json!(1));
    let lt_degraded =
        exec_cmd(&mut session, "proof.checkLanguageTool", json!({})).expect("degraded");
    assert!(lt_degraded.data["degradedReason"].is_string());
    assert_package_valid(&session, "m19 grammar and LT bounds");
}

fn assert_m19_hyphenation_thesaurus_and_readonly_bounds(read_dir: &Path, write_dir: &Path) {
    use rocx_proof::{LanguageTag, ProofEngine, ProofRunInput};

    let mut session = new_confined_emoji_session(read_dir.to_path_buf(), write_dir.to_path_buf());
    exec_cmd(&mut session, "edit.selectAll", json!({})).unwrap();
    exec_cmd(
        &mut session,
        "edit.insertText",
        json!({ "text": "Happy world" }),
    )
    .unwrap();
    let pid = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    // Valid hyphenation & suppressAutoHyphens round-trip.
    let hyph0 = exec_cmd(&mut session, "proof.getHyphenation", json!({})).expect("getHyphenation");
    assert_eq!(hyph0.data["auto_hyphenation"], json!(false));
    exec_cmd(
        &mut session,
        "proof.setHyphenation",
        json!({
            "autoHyphenation": true,
            "hyphenateCaps": false,
            "hyphenationZoneTwips": 360,
            "consecutiveHyphenLimit": 2,
            "minWordLength": 5,
            "minLeadingChars": 2,
            "minTrailingChars": 2,
            "acrossPageRule": "moveWord",
            "wordSpacing": { "enabled": true, "minPct": 80, "desiredPct": 100, "maxPct": 125 }
        }),
    )
    .expect("setHyphenation");
    assert_eq!(
        exec_cmd(
            &mut session,
            "paragraph.suppressAutoHyphens",
            json!({ "suppress": true })
        )
        .expect("suppress true")
        .data["suppress"],
        json!(true)
    );
    assert_eq!(
        exec_cmd(&mut session, "paragraph.suppressAutoHyphens", json!({}))
            .expect("toggle suppress off")
            .data["suppress"],
        json!(false)
    );

    // Out-of-range hyphenation & word-spacing parameters reject cleanly.
    for bad_hyph in [
        json!({ "hyphenationZoneTwips": 14_401 }),
        json!({ "consecutiveHyphenLimit": 51 }),
        json!({ "minWordLength": 1 }),
        json!({ "minWordLength": 33 }),
        json!({ "minLeadingChars": 0 }),
        json!({ "minLeadingChars": 17 }),
        json!({ "minTrailingChars": 0 }),
        json!({ "minTrailingChars": 17 }),
        json!({ "acrossPageRule": "invalidRule" }),
        json!({ "wordSpacing": { "minPct": 49, "desiredPct": 100, "maxPct": 120 } }),
        json!({ "wordSpacing": { "minPct": 101, "desiredPct": 110, "maxPct": 120 } }),
        json!({ "wordSpacing": { "minPct": 80, "desiredPct": 201, "maxPct": 220 } }),
        json!({ "wordSpacing": { "minPct": 80, "desiredPct": 90, "maxPct": 99 } }),
        json!({ "wordSpacing": { "minPct": 80, "desiredPct": 100, "maxPct": 501 } }),
        json!({ "wordSpacing": { "minPct": 95, "desiredPct": 90, "maxPct": 120 } }),
        json!({ "wordSpacing": { "minPct": 80, "desiredPct": 140, "maxPct": 130 } }),
    ] {
        assert!(exec_cmd(&mut session, "proof.setHyphenation", bad_hyph).is_err());
    }

    // Valid thesaurus lookup & synonym replacement + invalid thesaurus ranges.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: pid,
                utf16_offset: 2,
            },
        ))
        .unwrap();
    let th = exec_cmd(&mut session, "proof.thesaurusLookup", json!({})).expect("thesaurusLookup");
    assert_eq!(th.data["found"], json!(true));
    for bad_th in [
        (
            "proof.thesaurusLookup",
            json!({ "word": "happy", "language": "bad!" }),
        ),
        ("proof.thesaurusLookup", json!({ "word": " " })),
        (
            "proof.replaceWithSynonym",
            json!({ "synonym": "glad", "start": 4, "end": 1 }),
        ),
        (
            "proof.replaceWithSynonym",
            json!({ "synonym": "glad", "start": 0 }),
        ),
        (
            "proof.replaceWithSynonym",
            json!({ "synonym": "glad", "start": 0, "end": 9999 }),
        ),
        (
            "proof.replaceWithSynonym",
            json!({ "synonym": "glad", "paragraphId": 999_999, "start": 0, "end": 2 }),
        ),
        ("proof.replaceWithSynonym", json!({ "synonym": " " })),
        (
            "proof.replaceWithSynonym",
            json!({ "synonym": "a".repeat(129) }),
        ),
        (
            "proof.replaceWithSynonym",
            json!({ "synonym": "bad\x01syn" }),
        ),
    ] {
        assert!(exec_cmd(&mut session, bad_th.0, bad_th.1).is_err());
    }
    assert_eq!(
        exec_cmd(
            &mut session,
            "proof.replaceWithSynonym",
            json!({ "synonym": "glad" })
        )
        .expect("replaceWithSynonym")
        .data["replacement"],
        json!("Glad")
    );

    // ReadOnly protection rejects all M19 document mutators.
    exec_cmd(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .expect("readOnly protection");
    for (cmd_id, params) in [
        ("proof.setHyphenation", json!({ "autoHyphenation": false })),
        ("paragraph.suppressAutoHyphens", json!({ "suppress": true })),
        ("proof.replaceWithSynonym", json!({ "synonym": "joyful" })),
    ] {
        assert_eq!(
            exec_cmd(&mut session, cmd_id, params)
                .expect_err("readOnly rejects M19 mutation")
                .control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected
        );
    }

    // ProofEngine::new() isolation + thesaurus < 1 ms/lookup latency bound.
    let mut legacy = ProofEngine::new();
    let legacy_packs = legacy.list_dictionary_packs();
    assert_eq!(legacy_packs.len(), 1);
    assert_eq!(legacy_packs[0].language, "en-US");
    let legacy_spans = legacy
        .check_paragraph(
            rocx_contracts::NodeId(1),
            &[ProofRunInput {
                text: "a apple the the  was written",
                lang: Some("en-US"),
                no_proof: false,
            }],
        )
        .expect("legacy check_paragraph");
    assert!(
        legacy_spans
            .iter()
            .all(|s| s.category == rocx_proof::ProofCategory::Spelling),
        "legacy ProofEngine::new() must run 0 grammar/style rules, got {legacy_spans:?}"
    );

    let bundled = ProofEngine::with_bundled_packs();
    let queries = [
        ("happy", LanguageTag::parse("en-US")),
        ("fast", LanguageTag::parse("en-US")),
        ("gut", LanguageTag::parse("de-DE")),
        ("grand", LanguageTag::parse("fr-FR")),
        ("bueno", LanguageTag::parse("es-ES")),
    ];
    // The first lookup loads the language. Measure subsequent interactive lookups.
    for (word, lang) in &queries {
        assert!(bundled.lookup_thesaurus(word, lang).is_some());
    }
    let t_start = Instant::now();
    for _ in 0..40 {
        for (word, lang) in &queries {
            assert!(bundled.lookup_thesaurus(word, lang).is_some());
        }
    }
    let elapsed = t_start.elapsed();
    assert!(
        elapsed.as_secs_f64() < 0.2,
        "200 thesaurus lookups took {elapsed:?}, expected < 200ms (< 1ms/lookup)"
    );
    assert_package_valid(&session, "m19 hyphenation thesaurus readonly");
}

#[test]
fn m19_commands_registered_roundtrip_and_survive_hostile_sandbox_bounds() {
    const M19_COMMANDS: &[&str] = &[
        "proof.listDictionaries",
        "proof.installDictionary",
        "proof.removeDictionary",
        "proof.listCustomWords",
        "proof.removeCustomWord",
        "proof.getGrammarConfig",
        "proof.setGrammarConfig",
        "proof.ignoreRule",
        "proof.checkLanguageTool",
        "proof.getHyphenation",
        "proof.setHyphenation",
        "proof.thesaurusLookup",
        "proof.replaceWithSynonym",
        "paragraph.suppressAutoHyphens",
    ];

    let start = Instant::now();
    let root = TempDirGuard::new("m19");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    fs::create_dir_all(&read_dir).expect("create read dir");
    fs::create_dir_all(&write_dir).expect("create write dir");

    let registry = CommandRegistry::default_builtin();
    let payloads = build_m19_hostile_payloads();

    for &cmd_id in M19_COMMANDS {
        let meta = registry.meta(cmd_id).unwrap_or_else(|| {
            panic!("M19 command `{cmd_id}` must be registered in builtin_registry")
        });
        assert_hostile_command_sweep(meta, &payloads, &read_dir, &write_dir);

        let mut session = new_confined_emoji_session(read_dir.clone(), write_dir.clone());
        let cmd = CommandId::new(cmd_id).expect("valid CommandId");
        for payload in &payloads {
            if let Err(err) =
                session.execute_command(CommandRequest::new(cmd.clone(), payload.clone()))
            {
                let _ = err.control_error_code();
                let _ = err.disabled_reason_key();
            }
            assert_package_valid(&session, cmd_id);
        }
    }

    assert_m19_dictionary_bounds_and_roundtrip(&read_dir, &write_dir);
    assert_m19_grammar_languagetool_ssrf_bounds(&read_dir, &write_dir);
    assert_m19_hyphenation_thesaurus_and_readonly_bounds(&read_dir, &write_dir);

    assert!(
        start.elapsed().as_secs_f64() < 15.0,
        "M19 hostile fuzz exceeded budget: {:?}",
        start.elapsed()
    );
}

#[test]
fn m19_languagetool_check_matches_layout_content_hash_with_page_and_fldsimple_fields() {
    use std::io::{Read, Write};
    use std::sync::Arc;

    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{BlockBox, LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, write_zip_deterministic,
    };

    let body_xml = concat!(
        r#"<w:p><w:r><w:t xml:space="preserve">Page </w:t></w:r>"#,
        r#"<w:fldSimple w:instr="PAGE"><w:r><w:t>1</w:t></w:r></w:fldSimple>"#,
        r#"<w:r><w:t xml:space="preserve"> has grammar bug.</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t xml:space="preserve">See </w:t></w:r>"#,
        r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r>"#,
        r#"<w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>"#,
        r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r>"#,
        r#"<w:r><w:t>42</w:t></w:r>"#,
        r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#,
        r#"<w:r><w:t xml:space="preserve"> for grammar bug.</w:t></w:r></w:p>"#,
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml =
        format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .expect("deterministic zip");
    let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("parse pkg")
        .0;

    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let paras = session.store().body().index().paragraphs().to_vec();
    let p0 = paras[0];
    let p1 = paras[1];

    // Mock LT server matches `"bug"` in `"Page   has grammar bug."` (offset 19, len 3)
    // and `"See   for grammar bug."` (offset 18, len 3).
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).expect("bind LT");
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for offset in [19usize, 18usize] {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                requests.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let body = format!(
                    r#"{{"matches":[{{"message":"Field LT span","offset":{offset},"length":3,"replacements":[{{"value":"issue"}}],"rule":{{"id":"LT_FIELD_TEST","issueType":"grammar"}}}}]}}"#
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        }
        requests
    });

    exec_cmd(
        &mut session,
        "proof.setGrammarConfig",
        json!({
            "languageTool": {
                "enabled": true,
                "endpoint": format!("http://127.0.0.1:{port}/v2/check"),
                "allowRemote": false,
                "timeoutMs": 2000
            }
        }),
    )
    .expect("enable LT");
    let lt0 = exec_cmd(
        &mut session,
        "proof.checkLanguageTool",
        json!({ "paragraphId": p0.0 }),
    )
    .expect("check p0");
    assert_eq!(lt0.data["matchCount"], json!(1));
    let lt1 = exec_cmd(
        &mut session,
        "proof.checkLanguageTool",
        json!({ "paragraphId": p1.0 }),
    )
    .expect("check p1");
    assert_eq!(lt1.data["matchCount"], json!(1));
    let captured_requests = handle.join().expect("mock LT thread");
    assert_eq!(captured_requests.len(), 2);
    assert!(
        captured_requests[0].contains("text=Page+++has+grammar+bug."),
        "FldSimple PAGE must emit field placeholder space instead of cached text: {}",
        captured_requests[0]
    );
    assert!(
        captured_requests[1].contains("text=See+++for+grammar+bug."),
        "Complex FldChar PAGE must emit field placeholder space instead of cached `42`: {}",
        captured_requests[1]
    );

    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout_pkg = session.package().clone();
    let layout = layout_document_full(
        &layout_pkg,
        &measurer,
        Some(session.proof_mut()),
        &LayoutOptions::default(),
    )
    .expect("layout_document_full");

    let mut found_p0 = false;
    let mut found_p1 = false;
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            for blk in col.blocks.iter() {
                if let BlockBox::Paragraph(pb) = blk {
                    if pb.paragraph_id == p0 {
                        found_p0 = pb
                            .proof_spans
                            .iter()
                            .any(|sp| sp.code == "languagetool.LT_FIELD_TEST");
                    }
                    if pb.paragraph_id == p1 {
                        found_p1 = pb
                            .proof_spans
                            .iter()
                            .any(|sp| sp.code == "languagetool.LT_FIELD_TEST");
                    }
                }
            }
        }
    }
    assert!(
        found_p0,
        "FldSimple PAGE paragraph must surface LanguageTool overlay span in BlockBox::Paragraph::proof_spans"
    );
    assert!(
        found_p1,
        "Complex FldChar PAGE paragraph must surface LanguageTool overlay span in BlockBox::Paragraph::proof_spans"
    );
}

fn m20_test_crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn m20_push_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
    let len = u32::try_from(payload.len()).expect("png payload fits u32");
    out.extend_from_slice(&len.to_be_bytes());
    let start = out.len();
    out.extend_from_slice(tag);
    out.extend_from_slice(payload);
    let crc = m20_test_crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn m20_png_with_text_exif() -> Vec<u8> {
    let mut png = Vec::from(b"\x89PNG\r\n\x1a\n".as_slice());
    m20_push_png_chunk(&mut png, b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0]);
    m20_push_png_chunk(&mut png, b"tEXt", b"Author\0CameraOwner");
    m20_push_png_chunk(&mut png, b"eXIf", b"II*\0CameraOwner");
    m20_push_png_chunk(
        &mut png,
        b"IDAT",
        &[0x78, 0x9C, 0x63, 0x60, 0x00, 0x00, 0x00, 0x04, 0x00, 0x01],
    );
    m20_push_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn m20_push_jpeg_seg(out: &mut Vec<u8>, marker: u8, payload: &[u8]) {
    out.push(0xFF);
    out.push(marker);
    let len = u16::try_from(payload.len() + 2).expect("jpeg segment fits u16");
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(payload);
}

fn m20_jpeg_with_exif() -> Vec<u8> {
    let mut jpg = vec![0xFF, 0xD8];
    m20_push_jpeg_seg(
        &mut jpg,
        0xE0,
        b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x00\x00",
    );
    m20_push_jpeg_seg(&mut jpg, 0xE1, b"Exif\0\0CameraOwner");
    m20_push_jpeg_seg(&mut jpg, 0xFE, b"CameraOwner comment");
    m20_push_jpeg_seg(&mut jpg, 0xC0, &[8, 0, 1, 0, 1, 1, 1, 0x11, 0]);
    m20_push_jpeg_seg(&mut jpg, 0xDA, &[1, 1, 0, 0, 63, 0]);
    jpg.extend_from_slice(&[0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD9]);
    jpg
}

fn m20_build_dirty_privacy_pkg() -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
            <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
            <Default Extension="xml" ContentType="application/xml"/>
            <Default Extension="jpg" ContentType="image/jpeg"/>
            <Default Extension="png" ContentType="image/png"/>
            <Default Extension="bin" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.printerSettings"/>
            <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
            <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
            <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
            <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
            <Override PartName="/docProps/core.xml" ContentType="{CONTENT_TYPE_CORE_PROPERTIES}"/>
            <Override PartName="/docProps/app.xml" ContentType="{CONTENT_TYPE_EXTENDED_PROPERTIES}"/>
            <Override PartName="/docProps/custom.xml" ContentType="application/vnd.openxmlformats-officedocument.custom-properties+xml"/>
        </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
            <Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>
            <Relationship Id="rId2" Type="{REL_TYPE_CORE_PROPERTIES}" Target="docProps/core.xml"/>
            <Relationship Id="rId3" Type="{REL_TYPE_EXTENDED_PROPERTIES}" Target="docProps/app.xml"/>
            <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties" Target="docProps/custom.xml"/>
        </Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
            <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
            <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
            <Relationship Id="rId3" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
            <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/printerSettings" Target="printerSettings/printerSettings1.bin"/>
            <Relationship Id="rId5" Type="{REL_TYPE_IMAGE}" Target="media/photo.jpg"/>
            <Relationship Id="rId6" Type="{REL_TYPE_IMAGE}" Target="media/diagram.png"/>
        </Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
            <w:body>
                <w:p w:rsidR="00AA11BB" w:rsidRDefault="00AA11BB">
                    <w:commentRangeStart w:id="1"/>
                    <w:ins w:id="10" w:author="Alice Secret" w:date="2026-11-27T10:00:00Z">
                        <w:r w:rsidR="00AA11BB"><w:t>Kept clean text</w:t></w:r>
                    </w:ins>
                    <w:del w:id="11" w:author="Alice Secret" w:date="2026-11-27T10:01:00Z">
                        <w:r><w:delText>Removed secret</w:delText></w:r>
                    </w:del>
                    <w:commentRangeEnd w:id="1"/>
                    <w:r><w:commentReference w:id="1"/></w:r>
                </w:p>
                <w:sectPr w:rsidSect="00AA11BB">
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                    <w:printerSettings r:id="rId4"/>
                </w:sectPr>
            </w:body>
        </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}">
            <w:trackRevisions/>
            <w:saveThroughXslt w:xslt="https://example.invalid/Alice Secret.xsl"/>
            <w:rsids><w:rsidRoot w:val="00AA11BB"/><w:rsid w:val="00AA11BB"/></w:rsids>
        </w:settings>"#
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}">
            <w:comment w:id="1" w:author="Alice Secret" w:initials="AS" w:date="2026-11-27T10:02:00Z">
                <w:p><w:r><w:t>Private note</w:t></w:r></w:p>
            </w:comment>
        </w:comments>"#
    );
    let core = format!(
        r#"<cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}" xmlns:dcterms="{DCTERMS_NS}" xmlns:xsi="{XSI_NS}">
            <dc:title>Confidential Title</dc:title>
            <dc:creator>Alice Secret</dc:creator>
            <cp:lastModifiedBy>Bob Reviewer</cp:lastModifiedBy>
        </cp:coreProperties>"#
    );
    let app = format!(
        r#"<Properties xmlns="{APP_PROPS_NS}">
            <Application>SecretApp</Application>
            <Company>SecretCorp</Company>
            <Manager>Alice Secret</Manager>
        </Properties>"#
    );
    let custom = r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">
            <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="ClientCode"><vt:lpwstr>SecretClient99</vt:lpwstr></property>
        </Properties>"#;
    let jpg = m20_jpeg_with_exif();
    let png = m20_png_with_text_exif();
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/comments.xml".to_owned(), comments.as_bytes()),
        ("docProps/core.xml".to_owned(), core.as_bytes()),
        ("docProps/app.xml".to_owned(), app.as_bytes()),
        ("docProps/custom.xml".to_owned(), custom.as_bytes()),
        (
            "word/printerSettings/printerSettings1.bin".to_owned(),
            b"SecretPrinterBin",
        ),
        ("word/media/photo.jpg".to_owned(), &jpg),
        ("word/media/diagram.png".to_owned(), &png),
    ])
    .expect("zip dirty privacy pkg");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open dirty privacy pkg")
        .0
}

fn assert_zip_entries_zero_leaks(zip_bytes: &[u8], forbidden: &[&[u8]], label: &str) {
    let raw = read_zip_bounded(zip_bytes, &ResourceLimits::DEFAULT).expect("open archive");
    for entry in &raw.entries {
        assert!(
            !entry
                .raw_zip_name
                .to_ascii_lowercase()
                .contains("printersettings"),
            "{label}: printerSettings part leaked: {}",
            entry.raw_zip_name
        );
        for needle in forbidden {
            assert!(
                !entry.bytes.windows(needle.len()).any(|w| w == *needle),
                "{label}: raw secret `{}` leaked in ZIP entry `{}`",
                String::from_utf8_lossy(needle),
                entry.raw_zip_name
            );
        }
    }
}

#[test]
fn m20_commands_registered_and_survive_hostile_print_dpi_and_sandbox_bounds() {
    const M20_COMMANDS: &[&str] = &[
        "file.inspectExportLoss",
        "print.listPrinters",
        "print.planJob",
        "compare.merge3Way",
        "privacy.auditMetadata",
        "privacy.stripMetadata",
        "redact.addSelection",
        "redact.addRect",
        "redact.findAndMark",
        "redact.listMarks",
        "redact.removeMark",
        "redact.clearMarks",
        "redact.applyToDocument",
        "redact.exportFlattenedPdf",
    ];

    let root = TempDirGuard::new("m20-hostile");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    let outside_dir = root.path().join("outside");
    fs::create_dir_all(&read_dir).expect("create read");
    fs::create_dir_all(&write_dir).expect("create write");
    fs::create_dir_all(&outside_dir).expect("create outside");

    let registry = CommandRegistry::default_builtin();
    let mut payloads = hostile_object_payloads();
    payloads.push(json!({ "printerName": "-o evil", "tray": "Tray1" }));
    payloads.push(json!({ "printerName": "HP;rm -rf /", "tray": "Tray`id`" }));
    payloads.push(json!({ "printerName": "HP", "tray": "-Pevil" }));
    payloads.push(json!({ "dpi": 0 }));
    payloads.push(json!({ "dpi": 301 }));
    payloads.push(json!({ "format": "invalid_fmt" }));

    for &cmd_id in M20_COMMANDS {
        let meta = registry
            .meta(cmd_id)
            .unwrap_or_else(|| panic!("M20 command `{cmd_id}` must be registered"));
        assert_hostile_command_sweep(meta, &payloads, &read_dir, &write_dir);
    }

    let mut session = new_confined_emoji_session(read_dir.clone(), write_dir.clone());

    // 1. Adversarial printer & tray names (shell metacharacters, control chars, leading `-`)
    for bad_ident in [
        "-o",
        "-Pprinter",
        "HP;rm -rf /",
        "Printer|cat /etc/passwd",
        "Printer`id`",
        "Printer$(whoami)",
        "Printer\"quoted\"",
        "Printer'single'",
        "Printer\nNewline",
        "Printer\0Null",
    ] {
        assert!(
            exec_cmd(
                &mut session,
                "print.planJob",
                json!({ "printerName": bad_ident })
            )
            .is_err(),
            "forbidden printerName `{bad_ident:?}` must be rejected"
        );
        assert!(
            exec_cmd(
                &mut session,
                "print.planJob",
                json!({ "printerName": "SafePrinter", "tray": bad_ident })
            )
            .is_err(),
            "forbidden tray `{bad_ident:?}` must be rejected"
        );
    }

    // 2. Out-of-range DPI on redact.exportFlattenedPdf
    let safe_pdf = write_dir.join("out.pdf");
    for bad_dpi in [0u64, 71, 301, 99999] {
        assert!(
            exec_cmd(
                &mut session,
                "redact.exportFlattenedPdf",
                json!({ "outputPath": safe_pdf.to_string_lossy(), "dpi": bad_dpi })
            )
            .is_err(),
            "out-of-range dpi {bad_dpi} must be rejected"
        );
    }

    // 3. Sandbox escapes across compare.merge3Way, redact.exportFlattenedPdf, and M20 exports
    let ok_docx = read_dir.join("ok.docx");
    let out_docx = outside_dir.join("escape.docx");
    let blank_bytes = OoxmlPackage::new_blank().to_bytes().expect("blank bytes");
    fs::write(&ok_docx, &blank_bytes).expect("write ok.docx");
    fs::write(&out_docx, &blank_bytes).expect("write outside.docx");

    let merge_err = exec_cmd(
        &mut session,
        "compare.merge3Way",
        json!({
            "basePath": out_docx.to_string_lossy(),
            "oursPath": ok_docx.to_string_lossy(),
            "theirsPath": ok_docx.to_string_lossy(),
        }),
    )
    .expect_err("outside basePath must fail sandbox");
    assert_eq!(
        merge_err.control_error_code(),
        rocx_contracts::ControlErrorCode::Rejected
    );

    let merge_write_err = exec_cmd(
        &mut session,
        "compare.merge3Way",
        json!({
            "basePath": ok_docx.to_string_lossy(),
            "oursPath": ok_docx.to_string_lossy(),
            "theirsPath": ok_docx.to_string_lossy(),
            "outputPath": outside_dir.join("merged.docx").to_string_lossy(),
        }),
    )
    .expect_err("outside outputPath must fail sandbox");
    assert_eq!(
        merge_write_err.control_error_code(),
        rocx_contracts::ControlErrorCode::Rejected
    );

    let redact_escape_err = exec_cmd(
        &mut session,
        "redact.exportFlattenedPdf",
        json!({ "outputPath": outside_dir.join("leak.pdf").to_string_lossy() }),
    )
    .expect_err("outside redaction PDF must fail sandbox");
    assert_eq!(
        redact_escape_err.control_error_code(),
        rocx_contracts::ControlErrorCode::Rejected
    );

    for ext in ["rtf", "txt", "html", "epub", "odt", "pdf"] {
        let escape_export = outside_dir.join(format!("escape.{ext}"));
        let err = exec_cmd(
            &mut session,
            "file.export",
            json!({ "path": escape_export.to_string_lossy() }),
        )
        .expect_err("outside export must fail sandbox");
        assert_eq!(
            err.control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected
        );
    }
}

#[test]
fn m20_zero_leak_privacy_scrub_docx_odt_images_and_flattened_redacted_pdf() {
    let root = TempDirGuard::new("m20-zero-leak");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    fs::create_dir_all(&read_dir).expect("create read");
    fs::create_dir_all(&write_dir).expect("create write");

    // 1. Privacy scrub on dirty package with core/app/custom props, comments, revisions, RSIDs,
    //    printerSettings, JPEG EXIF, and PNG tEXt/eXIf metadata.
    let dirty_pkg = m20_build_dirty_privacy_pkg();
    let mut session = EditorSession::from_package(
        dirty_pkg,
        None,
        SessionConfig {
            sandbox: PathSandbox::confined(vec![read_dir], vec![write_dir.clone()]),
            ..SessionConfig::default()
        },
    )
    .expect("session from dirty pkg");

    let audit_before =
        exec_cmd(&mut session, "privacy.auditMetadata", json!({})).expect("audit before");
    assert_eq!(audit_before.data["hasFindings"], json!(true));
    assert!(
        audit_before.data["imagesWithMetadata"]
            .as_u64()
            .unwrap_or(0)
            >= 2
    );

    exec_cmd(
        &mut session,
        "privacy.stripMetadata",
        json!({ "all": true }),
    )
    .expect("strip metadata");
    let audit_after =
        exec_cmd(&mut session, "privacy.auditMetadata", json!({})).expect("audit after");
    assert_eq!(audit_after.data["hasFindings"], json!(false));

    let clean_docx = write_dir.join("scrubbed.docx");
    let clean_odt = write_dir.join("scrubbed.odt");
    exec_cmd(
        &mut session,
        "file.saveAs",
        json!({ "path": clean_docx.to_string_lossy() }),
    )
    .expect("save scrubbed docx");
    exec_cmd(
        &mut session,
        "file.export",
        json!({ "path": clean_odt.to_string_lossy(), "format": "odt" }),
    )
    .expect("export scrubbed odt");

    let forbidden: &[&[u8]] = &[
        b"Alice Secret",
        b"Bob Reviewer",
        b"Confidential Title",
        b"SecretCorp",
        b"SecretApp",
        b"SecretClient99",
        b"Private note",
        b"Removed secret",
        b"CameraOwner",
        b"SecretPrinterBin",
        b"00AA11BB",
        b"w:rsid",
    ];
    let docx_bytes = fs::read(&clean_docx).expect("read scrubbed docx");
    assert_zip_entries_zero_leaks(&docx_bytes, forbidden, "scrubbed.docx");
    let (clean_docx_pkg, _) =
        OoxmlPackage::from_bytes(&docx_bytes, &ResourceLimits::DEFAULT).expect("reopen clean docx");
    let clean_docx_xml = rocx_store::serialize_ooxml_part(clean_docx_pkg.main_part())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .expect("serialize clean docx");
    assert!(
        clean_docx_xml.contains("Kept clean text"),
        "scrubbed.docx must preserve clean body text"
    );

    let odt_bytes = fs::read(&clean_odt).expect("read scrubbed odt");
    assert_zip_entries_zero_leaks(&odt_bytes, forbidden, "scrubbed.odt");
    let clean_odt_pkg = import_odt_to_package(&odt_bytes, &ImportOptions::default())
        .expect("reimport clean odt")
        .package;
    let clean_odt_xml = rocx_store::serialize_ooxml_part(clean_odt_pkg.main_part())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .expect("serialize clean odt");
    assert!(
        clean_odt_xml.contains("Kept clean text"),
        "scrubbed.odt must preserve clean body text"
    );

    // 2. Zero-leak flattened redaction PDF
    let mut redact_session = new_confined_emoji_session(vec_path(&write_dir), write_dir.clone());
    exec_cmd(
        &mut redact_session,
        "edit.insertText",
        json!({ "text": "Public safe line." }),
    )
    .expect("insert public line");
    exec_cmd(&mut redact_session, "edit.splitParagraph", json!({})).expect("split paragraph");
    exec_cmd(
        &mut redact_session,
        "edit.insertText",
        json!({ "text": "Confidential SSN 999-00-1234." }),
    )
    .expect("insert confidential line");
    let marked = exec_cmd(
        &mut redact_session,
        "redact.findAndMark",
        json!({ "query": "999-00-1234" }),
    )
    .expect("findAndMark");
    assert!(marked.data["addedCount"].as_u64().unwrap_or(0) >= 1);

    let redacted_pdf = write_dir.join("redacted.pdf");
    exec_cmd(
        &mut redact_session,
        "redact.exportFlattenedPdf",
        json!({
            "outputPath": redacted_pdf.to_string_lossy(),
            "dpi": 150,
            "style": "black",
            "stripAllMetadata": true
        }),
    )
    .expect("export flattened redacted PDF");

    let pdf_bytes = fs::read(&redacted_pdf).expect("read redacted pdf");
    for forbidden_marker in [
        &b"/Font"[..],
        b"/StructTreeRoot",
        b"/Outlines",
        b"/Annots",
        b"/Info",
        b"/Metadata",
        b"/Producer",
        b"/Creator",
        b"999-00-1234",
        b"Confidential SSN",
        b"Public safe line",
    ] {
        assert!(
            !pdf_bytes
                .windows(forbidden_marker.len())
                .any(|w| w == forbidden_marker),
            "flattened redaction PDF leaked forbidden marker `{}`",
            String::from_utf8_lossy(forbidden_marker)
        );
    }

    let reimported = import_pdf_to_docx(&pdf_bytes, &ImportOptions::default())
        .expect("reimport flattened redaction pdf");
    let mut extracted_chars = 0usize;
    let mut text_node_chars = 0usize;
    let mut drawing_count = 0usize;
    fn count_chars(
        el: &OoxmlElement,
        total: &mut usize,
        raw_text: &mut usize,
        drawings: &mut usize,
    ) {
        if el.kind == NodeKind::Drawing {
            *drawings += 1;
        }
        if el.is_wml("p") {
            *total += project_final_paragraph_text(el)
                .chars()
                .filter(|&c| c != '\u{FFFC}' && !c.is_whitespace())
                .count();
        }
        for child in &el.children {
            match child {
                rocx_store::OoxmlNode::Element(sub) => count_chars(sub, total, raw_text, drawings),
                rocx_store::OoxmlNode::Text(t) if el.is_wml("t") => {
                    *raw_text += t.value.chars().count();
                }
                _ => {}
            }
        }
    }
    count_chars(
        &reimported.package.main_part().root,
        &mut extracted_chars,
        &mut text_node_chars,
        &mut drawing_count,
    );
    assert_eq!(
        extracted_chars, 0,
        "flattened redaction PDF must yield 0 extracted chars on PdfImporter"
    );
    assert_eq!(
        text_node_chars, 0,
        "flattened redaction PDF must yield 0 <w:t> chars on PdfImporter"
    );
    assert!(
        drawing_count >= 1,
        "flattened redaction PDF must contain >= 1 raster page drawing on PdfImporter"
    );
}

fn vec_path(p: &Path) -> PathBuf {
    p.to_path_buf()
}
