#![forbid(unsafe_code)]

mod common;

use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_contracts::{
    EngineError, PartId, ResourceLimits, TemplateTargetPolicy, classify_attached_template_target,
    sanitize_hyperlink_url,
};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, ElementMeta, NodeIdAllocator, NodeKind,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlAttribute, OoxmlElement, OoxmlPackage, OoxmlProperty,
    PrefixTag, REL_TYPE_ATTACHED_TEMPLATE, REL_TYPE_HYPERLINK, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_STYLES, StoreError, StoreRejection, StyleDefinition, StyleKind, StyleOp, TargetMode,
    TemplateUpdateOutcome, TemplatesConfig, TreeDocOp, TreeDocumentStore, TreePackageStore,
    XmlNamespace, add_relationship, apply_attached_template_on_open, embedded_default_normal_dotx,
    ensure_settings_part, get_style, is_ole2_compound_binary, load_or_default_normal_template,
    normalize_part_name, open_template_for_editing, read_xml_bounded, read_zip_bounded,
    resolve_internal_target, upsert_settings_element,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use common::{
    TINY_PNG_BYTES, WML_NS, build_standard_docx_bytes, build_zip_from_entries, open_docx,
};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    root: PathBuf,
    links: Vec<PathBuf>,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "rust_docx_sec_{prefix}_{}_{}",
            std::process::id(),
            seq
        ));
        std::fs::create_dir_all(&root).expect("create temp dir");
        Self {
            root,
            links: Vec::new(),
        }
    }

    fn path(&self) -> &Path {
        &self.root
    }

    fn register_link(&mut self, link: PathBuf) {
        self.links.push(link);
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        // Remove directory junctions / symlinks BEFORE recursive deletion so external targets remain untouched.
        for link in self.links.drain(..).rev() {
            if std::fs::symlink_metadata(&link).is_ok() && std::fs::remove_dir(&link).is_err() {
                let _ = std::fs::remove_file(&link);
            }
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn build_single_entry_zip(name: &str, payload: &[u8], method: CompressionMethod) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(method);
        writer.start_file(name, opts).expect("start_file");
        writer.write_all(payload).expect("write_all");
        writer.finish().expect("finish");
    }
    cursor.into_inner()
}

fn patch_uncompressed_size_in_zip(bytes: &mut [u8], expected_orig: u32, patched: u32) {
    let orig_le = expected_orig.to_le_bytes();
    let patched_le = patched.to_le_bytes();
    assert_eq!(&bytes[0..4], b"PK\x03\x04");
    assert_eq!(&bytes[22..26], &orig_le);
    bytes[22..26].copy_from_slice(&patched_le);

    let cd_pos = bytes
        .windows(4)
        .position(|w| w == b"PK\x01\x02")
        .expect("central directory header");
    assert_eq!(&bytes[cd_pos + 24..cd_pos + 28], &orig_le);
    bytes[cd_pos + 24..cd_pos + 28].copy_from_slice(&patched_le);
}

fn mark_entry_encrypted(bytes: &mut [u8]) {
    assert_eq!(&bytes[0..4], b"PK\x03\x04");
    let local_flags = u16::from_le_bytes([bytes[6], bytes[7]]) | 0x0001;
    bytes[6..8].copy_from_slice(&local_flags.to_le_bytes());

    let cd_pos = bytes
        .windows(4)
        .position(|w| w == b"PK\x01\x02")
        .expect("central directory header");
    let cd_flags = u16::from_le_bytes([bytes[cd_pos + 8], bytes[cd_pos + 9]]) | 0x0001;
    bytes[cd_pos + 8..cd_pos + 10].copy_from_slice(&cd_flags.to_le_bytes());
}

#[test]
fn rejects_ole2_encrypted_containers_and_encrypted_zip_entries() {
    let ole2 = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1encrypted-ms-offcrypto-stream";
    assert!(is_ole2_compound_binary(ole2));
    assert!(matches!(
        OoxmlPackage::from_bytes(ole2, &ResourceLimits::DEFAULT),
        Err(StoreError::Contract(
            EngineError::EncryptedDocumentUnsupported
        ))
    ));
    assert!(matches!(
        open_template_for_editing(ole2, &ResourceLimits::DEFAULT),
        Err(StoreError::Contract(
            EngineError::EncryptedDocumentUnsupported
        ))
    ));

    let mut encrypted_zip = build_single_entry_zip(
        "word/document.xml",
        b"<w:document/>",
        CompressionMethod::Stored,
    );
    mark_entry_encrypted(&mut encrypted_zip);
    assert!(matches!(
        read_zip_bounded(&encrypted_zip, &ResourceLimits::DEFAULT),
        Err(StoreError::Contract(
            EngineError::EncryptedDocumentUnsupported
        ))
    ));
    assert!(matches!(
        OoxmlPackage::from_bytes(&encrypted_zip, &ResourceLimits::DEFAULT),
        Err(StoreError::Contract(
            EngineError::EncryptedDocumentUnsupported
        ))
    ));
}

#[test]
fn enforces_zip_bombs_deceptive_header_and_tiny_high_ratio_xml_exemption() {
    // 1) Review Focus #1: Valid tiny <64 KiB high-ratio (>100:1) XML opens cleanly in a full .docx.
    let repeated_text = "A".repeat(60_000);
    let tiny_doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>{repeated_text}</w:t></w:r></w:p></w:body></w:document>"#
    );
    assert!(
        tiny_doc_xml.len() > 50_000
            && tiny_doc_xml.len() < ResourceLimits::DEFAULT.inflate_ratio_floor_bytes
    );
    let tiny_docx = build_standard_docx_bytes(&tiny_doc_xml, None, None, &[], &[], &[]);
    let archive = ZipArchive::new(Cursor::new(&tiny_docx)).expect("inspect tiny zip");
    let doc_meta = archive
        .index_for_name("word/document.xml")
        .expect("doc index");
    let compressed_len = archive
        .by_index_data(doc_meta)
        .expect("doc entry data")
        .compressed_size()
        .max(1);
    assert!(
        (tiny_doc_xml.len() as u64) / compressed_len > 100,
        "expected >100:1 compression ratio on tiny XML"
    );
    drop(archive);
    let (opened_tiny, warnings) = OoxmlPackage::from_bytes(&tiny_docx, &ResourceLimits::DEFAULT)
        .expect("tiny high-ratio XML below 64 KiB floor must open cleanly");
    assert!(warnings.is_empty());
    assert_eq!(
        opened_tiny.main_part().part_id.as_str(),
        "word/document.xml"
    );

    // 2) Review Focus #1: Deceptive ZIP header bomb (uncompressed_size = 100) expanding past cap.
    let bomb_payload = vec![b'A'; 8_192];
    let mut deceptive = build_single_entry_zip(
        "word/document.xml",
        &bomb_payload,
        CompressionMethod::Deflated,
    );
    patch_uncompressed_size_in_zip(&mut deceptive, bomb_payload.len() as u32, 100);
    let part_cap = ResourceLimits {
        max_part_bytes: 2_048,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        OoxmlPackage::from_bytes(&deceptive, &part_cap),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    // 3) Ratio > 100 above the 4 MiB small-entry grace rejected.
    let zeros_over_floor = vec![0u8; 8 * 1024 * 1024];
    let ratio_bomb = build_single_entry_zip(
        "word/bomb.bin",
        &zeros_over_floor,
        CompressionMethod::Deflated,
    );
    assert!(matches!(
        OoxmlPackage::from_bytes(&ratio_bomb, &ResourceLimits::DEFAULT),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    // 4) Entry count limit, part bytes limit, and aggregate package bytes limit.
    let multi = build_zip_from_entries(&[
        ("a.xml", b"123456".as_slice()),
        ("b.xml", b"123456".as_slice()),
        ("c.xml", b"123456".as_slice()),
    ]);
    let entry_cap = ResourceLimits {
        max_package_entries: 2,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        OoxmlPackage::from_bytes(&multi, &entry_cap),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    let pkg_cap = ResourceLimits {
        max_package_bytes: 12,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        OoxmlPackage::from_bytes(&multi, &pkg_cap),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    let single_cap = ResourceLimits {
        max_part_bytes: 5,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        OoxmlPackage::from_bytes(&multi, &single_cap),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));
}

#[test]
fn blocks_traversal_encoding_drive_unc_and_prototype_pollution_paths() {
    let hostile_zip_paths = [
        "../evil.xml",
        "..\\evil.xml",
        "word/../evil.xml",
        "word\\..\\evil.xml",
        "word/./a.xml",
        "word\\.\\a.xml",
        "C:/win.ini",
        "C:\\win.ini",
        "//srv/share/a.xml",
        "\\\\srv\\share\\a.xml",
        "word\\\\a.xml",
        "word/%2e%2e/a.xml",
        "word\\%2e%2e\\a.xml",
        "word/a%2fb.xml",
        "word/a%5cb.xml",
        "word\\a%5cb.xml",
        "word/__proto__/a.xml",
        "word\\__proto__\\a.xml",
        "word/constructor/a.xml",
        "word/prototype/a.xml",
        "word/trail./a.xml",
        "word\\trail.\\a.xml",
        "word/a\x00.xml",
        "word\\a\x00.xml",
    ];

    let doc_part = PartId::new("word/document.xml").expect("doc part");
    assert_eq!(
        resolve_internal_target(Some(&doc_part), "../customXml/item1.xml")
            .expect("single parent traversal inside package is valid")
            .as_str(),
        "customXml/item1.xml"
    );
    // Strict OPC part-name API continues to reject backslashes directly.
    assert!(normalize_part_name("word\\a.xml").is_err());
    for path in hostile_zip_paths {
        assert!(
            normalize_part_name(path).is_err(),
            "normalize_part_name must reject `{path}`"
        );
        let zip = build_single_entry_zip(path, b"<x/>", CompressionMethod::Stored);
        assert!(
            matches!(
                OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT),
                Err(StoreError::BadPartName(_))
            ),
            "OoxmlPackage::from_bytes must reject ZIP entry `{path}`"
        );
    }

    for rel_target in [
        "../../evil.xml",
        "word/../../../evil.xml",
        "word\\a.xml",
        "C:/win.ini",
        "//srv/share/a.xml",
        "word/%2e%2e/a.xml",
        "word/a%2fb.xml",
        "word/a%5cb.xml",
        "word/__proto__/a.xml",
        "word/constructor/a.xml",
        "word/prototype/a.xml",
        "word/trail./a.xml",
        "word/a\x00.xml",
        "https://evil.example/a.xml",
    ] {
        assert!(
            resolve_internal_target(Some(&doc_part), rel_target).is_err(),
            "resolve_internal_target must reject `{rel_target}`"
        );
    }

    // Traversal in `.rels` internal Target is rejected on package open.
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let bad_doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="../../outside.xml"/></Relationships>"#
    );
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let bad_rels_zip = build_zip_from_entries(&[
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("word/_rels/document.xml.rels", bad_doc_rels.as_bytes()),
        ("word/document.xml", doc.as_bytes()),
    ]);
    assert!(matches!(
        OoxmlPackage::from_bytes(&bad_rels_zip, &ResourceLimits::DEFAULT),
        Err(StoreError::BadPartName(_))
    ));
}

#[test]
fn rejects_dtd_xxe_billion_laughs_and_unknown_entities() {
    let limits = ResourceLimits::DEFAULT;

    assert!(matches!(
        read_xml_bounded(
            b"<!DOCTYPE foo [<!ENTITY xxe SYSTEM \"file:///etc/passwd\">]><foo>&xxe;</foo>",
            &limits
        ),
        Err(StoreError::DtdForbidden)
    ));
    assert!(matches!(
        read_xml_bounded(
            b"<!DOCTYPE lolz [<!ENTITY lol \"lol\"><!ENTITY lol2 \"&lol;&lol;\">]><lolz>&lol2;</lolz>",
            &limits
        ),
        Err(StoreError::DtdForbidden)
    ));
    assert!(matches!(
        read_xml_bounded(b"<!ENTITY a \"x\"><x/>", &limits),
        Err(StoreError::EntityForbidden)
    ));
    assert!(matches!(
        read_xml_bounded(b"<x>&unknown;</x>", &limits),
        Err(StoreError::EntityForbidden)
    ));
    assert!(matches!(
        read_xml_bounded(b"<x a=\"&unknown;\"/>", &limits),
        Err(StoreError::EntityForbidden)
    ));

    let mut utf16_entity = vec![0xFFu8, 0xFE];
    for u in "<!ENTITY a \"x\"><x/>".encode_utf16() {
        utf16_entity.extend_from_slice(&u.to_le_bytes());
    }
    assert!(matches!(
        read_xml_bounded(&utf16_entity, &limits),
        Err(StoreError::EntityForbidden)
    ));

    let xxe_doc = format!(
        r#"<?xml version="1.0"?><!DOCTYPE w:document [<!ENTITY xxe SYSTEM "file:///etc/passwd">]><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>&xxe;</w:t></w:r></w:p></w:body></w:document>"#
    );
    let xxe_zip = build_standard_docx_bytes(&xxe_doc, None, None, &[], &[], &[]);
    assert!(matches!(
        OoxmlPackage::from_bytes(&xxe_zip, &limits),
        Err(StoreError::DtdForbidden)
    ));
}

#[test]
fn enforces_xml_depth_node_char_and_memory_budgets() {
    let limits = ResourceLimits::DEFAULT;

    let mut deep = String::new();
    for _ in 0..260 {
        deep.push_str("<a>");
    }
    for _ in 0..260 {
        deep.push_str("</a>");
    }
    assert!(matches!(
        read_xml_bounded(deep.as_bytes(), &limits),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    let deep_doc_zip = build_standard_docx_bytes(&deep, None, None, &[], &[], &[]);
    assert!(matches!(
        OoxmlPackage::from_bytes(&deep_doc_zip, &limits),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    let node_cap = ResourceLimits {
        max_xml_nodes: 5,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        read_xml_bounded(b"<r><a/><b/><c/><d/><e/><f/></r>", &node_cap),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    let char_cap = ResourceLimits {
        max_text_chars: 10,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        read_xml_bounded(b"<r>0123456789ABCDEF</r>", &char_cap),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    let mem_cap = ResourceLimits {
        max_memory_bytes: 512,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        read_xml_bounded(b"<r><a/><b/><c/><d/><e/><f/></r>", &mem_cap),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));
}

#[test]
fn enforces_hyperlink_scheme_allowlist_across_contract_package_and_store_ops() {
    for hostile in [
        "java\tscript:alert(1)",
        "data:text/html,<script>alert(1)</script>",
        "vbscript:msgbox(1)",
        "file:///C:/Windows/win.ini",
        "https:///missing-host",
    ] {
        assert_eq!(
            sanitize_hyperlink_url(hostile),
            None,
            "expected None for {hostile}"
        );
    }

    assert_eq!(
        sanitize_hyperlink_url("  HTTPS://example.com/a\tb\nc "),
        Some("https://example.com/abc".to_owned())
    );
    assert_eq!(
        sanitize_hyperlink_url("mailto:sec@example.org"),
        Some("mailto:sec@example.org".to_owned())
    );
    assert_eq!(
        sanitize_hyperlink_url("tel:+15550199"),
        Some("tel:+15550199".to_owned())
    );
    assert_eq!(
        sanitize_hyperlink_url("ftp://files.example.org/pub"),
        Some("ftp://files.example.org/pub".to_owned())
    );

    // Opened package preserves raw external target without auto-fetching and sets sanitized_hyperlink = None.
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{OPC_RELS_NS}"><w:body><w:p><w:r><w:t>Click</w:t></w:r></w:p></w:body></w:document>"#
    );
    let zip = build_standard_docx_bytes(
        &doc_xml,
        None,
        None,
        &[],
        &[("rId9", REL_TYPE_HYPERLINK, "java&#x9;script:alert(1)", true)],
        &[],
    );
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("open pkg");
    assert_eq!(pkg.external_targets().len(), 1);
    assert_eq!(pkg.external_targets()[0].sanitized_hyperlink, None);

    // Store ops reject hostile hyperlink URLs on InsertHyperlink, SetHyperlinkTarget, and SetDrawingMetadata.
    let mut store = TreeDocumentStore::new(pkg);
    let p0 = store.index().paragraphs()[0];
    for hostile in [
        "java\tscript:alert(1)",
        "data:text/html,x",
        "vbscript:x",
        "file:///etc/passwd",
    ] {
        assert!(matches!(
            store.transact([TreeDocOp::InsertHyperlink {
                paragraph_id: p0,
                start: 0,
                end: 5,
                url: Some(hostile.to_owned()),
                anchor: None,
                tooltip: None,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
    }

    store
        .transact([TreeDocOp::InsertDrawing {
            paragraph_id: p0,
            offset: 0,
            width_emu: 914_400,
            height_emu: 914_400,
            content_type: "image/png".to_owned(),
            bytes: TINY_PNG_BYTES.to_vec(),
            name: "Pic".to_owned(),
            alt_text: None,
            anchor: None,
        }])
        .expect("insert drawing");
    let drawing_id = store.index().drawings()[0];
    assert!(matches!(
        store.transact([TreeDocOp::SetDrawingMetadata {
            drawing_id,
            name: None,
            alt_text: None,
            title: None,
            hyperlink: Some(Some("data:text/html,evil".to_owned())),
            decorative: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
}

#[test]
fn blocks_unc_remote_traversal_and_os_junction_or_symlink_attached_templates() {
    let trusted = Path::new(r"C:\Users\demo\AppData\Roaming\Rocx\Templates");
    assert_eq!(
        classify_attached_template_target(r"\\evil-smb\share\normal.dotx", trusted),
        TemplateTargetPolicy::BlockUnc
    );
    assert_eq!(
        classify_attached_template_target("file://evil-smb/share/normal.dotx", trusted),
        TemplateTargetPolicy::BlockUnc
    );
    assert_eq!(
        classify_attached_template_target("https://evil.example/evil.dotx", trusted),
        TemplateTargetPolicy::BlockRemote
    );
    assert_eq!(
        classify_attached_template_target(
            r"C:\Users\demo\AppData\Roaming\Rocx\Templates\..\escape.dotx",
            trusted
        ),
        TemplateTargetPolicy::PromptUserLocal
    );

    // Review Focus #2: Real OS symlink (Unix) OR unprivileged Windows NTFS directory junction (cmd /C mklink /J)
    // inside trusted_dir pointing outside to outside_dir/secret.dotx must be blocked before reading bytes.
    let guard = TempDirGuard::new("attached_tpl_escape");
    let trusted_dir = guard.path().join("trusted");
    let outside_dir = guard.path().join("outside");
    std::fs::create_dir_all(&trusted_dir).expect("create trusted_dir");
    std::fs::create_dir_all(&outside_dir).expect("create outside_dir");

    let mut tpl_store = TreePackageStore::new(embedded_default_normal_dotx());
    let mut secret_style = StyleDefinition::new(StyleKind::Paragraph, "SecretInjected", "Secret");
    secret_style.r_pr = vec![OoxmlProperty::val("color", "FF0000")];
    tpl_store
        .apply_style_op(StyleOp::CreateStyle(secret_style))
        .expect("add marker style to outside template");
    let secret_dotx_bytes = tpl_store
        .package()
        .to_bytes()
        .expect("serialize outside dotx");
    let secret_dotx_path = outside_dir.join("secret.dotx");
    std::fs::write(&secret_dotx_path, &secret_dotx_bytes).expect("write outside secret.dotx");

    let mut guard = guard;
    let escaped_dir = trusted_dir.join("linked_dir");
    create_escape_directory_link(&escaped_dir, &outside_dir);
    guard.register_link(escaped_dir.clone());
    let escaped_target = escaped_dir.join("secret.dotx");
    assert!(
        escaped_target.exists(),
        "junction/symlink target must exist for test"
    );

    let mut doc = OoxmlPackage::new_blank();
    attach_raw_template_target(&mut doc, &path_to_file_uri_for_test(&escaped_target), true);

    let outcome =
        apply_attached_template_on_open(&mut doc, &trusted_dir, &ResourceLimits::DEFAULT, false)
            .expect("blocked outcome must not error");
    assert!(
        matches!(
            outcome,
            TemplateUpdateOutcome::Blocked {
                policy: TemplateTargetPolicy::AllowAutoUpdate,
                ..
            }
        ),
        "expected Blocked outcome for junction/symlink escape, got {outcome:?}"
    );
    assert!(
        get_style(&doc, "SecretInjected").is_none(),
        "styles from escaped template must NOT be imported"
    );

    // Also verify load_or_default_normal_template blocks a junction/symlink escape inside trusted_dir.
    let cfg = TemplatesConfig {
        templates_dir: Some(trusted_dir),
        normal_template_filename: "linked_dir/secret.dotx".to_owned(),
    };
    assert!(matches!(
        load_or_default_normal_template(&cfg, &ResourceLimits::DEFAULT),
        Err(StoreError::Contract(EngineError::SecurityViolation(_)))
    ));
    assert!(
        secret_dotx_path.exists(),
        "outside secret.dotx must remain untouched"
    );
}

#[test]
fn rejects_dde_and_include_fields_and_keeps_loaded_dangerous_fields_inert() {
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> DDEAUTO cmd "/c calc.exe" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>inert</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(open_docx(&doc_xml, None, None));
    let p0 = store.index().paragraphs()[0];

    for dangerous in [
        r#"DDE Excel System "R1C1""#,
        r#"DDEAUTO cmd "/c calc.exe""#,
        r#"INCLUDETEXT "C:\\secret.docx""#,
        r#"INCLUDEPICTURE "https://evil.example/tracker.png""#,
        r#"IMPORT "C:\\secret.txt""#,
        r#"MACROBUTTON DoEvil Click"#,
        r#"LINK Word.Document "C:\\x.docx""#,
        r#"EMBED Package"#,
        r#"DATABASE \d "C:\\db.mdb""#,
    ] {
        assert!(
            matches!(
                store.transact([TreeDocOp::InsertComplexField {
                    paragraph_id: p0,
                    offset: 0,
                    instruction: dangerous.to_owned(),
                    result: None,
                }]),
                Err(StoreRejection::InvalidArgs(_))
            ),
            "expected InvalidArgs rejection for `{dangerous}`"
        );
    }

    // Refreshing fields on a package containing an inert DDEAUTO field leaves it unexecuted and untouched.
    store
        .transact([TreeDocOp::RefreshFieldResults {
            overrides: BTreeMap::new(),
        }])
        .expect("refresh safe fields ignores inert DDEAUTO");
}

fn attach_raw_template_target(pkg: &mut OoxmlPackage, raw_target: &str, update_on_open: bool) {
    let settings_id = ensure_settings_part(pkg).expect("ensure settings");
    let rel_id = add_relationship(
        pkg,
        Some(&settings_id),
        REL_TYPE_ATTACHED_TEMPLATE,
        raw_target,
        TargetMode::External,
    )
    .expect("add attachedTemplate rel");
    let mut alloc = NodeIdAllocator::new();
    let attached = OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("attachedTemplate"),
        meta: ElementMeta::from_parts(None, Arc::from([])),
        attributes: Box::new([OoxmlAttribute::new(
            XmlNamespace::Rels,
            "id",
            Some(Arc::from("r")),
            rel_id,
        )]),
        children: Box::new([]),
    };
    upsert_settings_element(pkg, "attachedTemplate", Some(attached)).expect("set attachedTemplate");
    if update_on_open {
        let update = OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("updateStylesOnOpen"),
            meta: None,
            attributes: Box::new([]),
            children: Box::new([]),
        };
        upsert_settings_element(pkg, "updateStylesOnOpen", Some(update))
            .expect("set updateStylesOnOpen");
    }
}

fn path_to_file_uri_for_test(path: &Path) -> String {
    let s = path.to_str().expect("utf8 temp path").replace('\\', "/");
    if s.starts_with('/') {
        format!("file://{s}")
    } else {
        format!("file:///{s}")
    }
}

#[cfg(target_os = "windows")]
fn create_escape_directory_link(link: &Path, target: &Path) {
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .expect("run mklink /J")
        .status;
    assert!(status.success(), "cmd /C mklink /J failed");
}

#[cfg(unix)]
fn create_escape_directory_link(link: &Path, target: &Path) {
    std::os::unix::fs::symlink(target, link).expect("create directory symlink");
}
