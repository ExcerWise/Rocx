use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_contracts::{EngineError, PartId, ResourceLimits, TemplateTargetPolicy};

use super::{
    TemplateUpdateOutcome, TemplatesConfig, apply_attached_template_on_open,
    convert_to_macro_template, convert_to_template, default_templates_dir,
    default_templates_dir_with_env, embedded_default_normal_dotx, inspect_attached_template,
    load_or_default_normal_template, new_document_from_template, open_template_for_editing,
};
use crate::errors::StoreError;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, PrefixTag, WML_NS, XmlNamespace};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    PackageKind, REL_TYPE_ATTACHED_TEMPLATE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, TargetMode, write_zip_deterministic,
};
use crate::ops::OoxmlProperty;
use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
use crate::package::OoxmlPackage;
use crate::package_edit::{
    add_relationship, ensure_settings_part, settings_part_id, upsert_settings_element,
};
use crate::store::TreePackageStore;
use crate::styles::{StyleDefinition, StyleKind, StyleOp, StylePatch, get_style};
use crate::tree::{ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    root: PathBuf,
    junctions_or_symlinks: Vec<PathBuf>,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("rust_docx_{prefix}_{}_{}", std::process::id(), seq));
        std::fs::create_dir_all(&root).expect("create temp root");
        Self {
            root,
            junctions_or_symlinks: Vec::new(),
        }
    }

    fn register_link(&mut self, link: PathBuf) {
        self.junctions_or_symlinks.push(link);
    }

    fn path(&self) -> &Path {
        &self.root
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        // Remove directory junctions / symlinks before recursive deletion so external targets are untouched.
        for link in self.junctions_or_symlinks.drain(..).rev() {
            if std::fs::symlink_metadata(&link).is_ok() && std::fs::remove_dir(&link).is_err() {
                let _ = std::fs::remove_file(&link);
            }
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn assert_d9_roundtrip(pkg: &OoxmlPackage) {
    let bytes = pkg.to_bytes().expect("serialize package");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reopen package");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    for (part_id, part) in pkg.parts() {
        let reopened_part = reopened
            .part(part_id)
            .expect("reopened package missing modeled part");
        assert_eq!(
            canonical_ooxml_fingerprint(part),
            canonical_ooxml_fingerprint(reopened_part),
            "fingerprint mismatch for {}",
            part_id.as_str()
        );
    }
    assert_eq!(
        diff_semantic_digests(&semantic_digest(pkg), &semantic_digest(&reopened)),
        Vec::new()
    );
}

fn enable_update_styles_on_open(pkg: &mut OoxmlPackage) {
    let mut alloc = NodeIdAllocator::new();
    let elem = OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("updateStylesOnOpen"),
        meta: None,
        attributes: Box::new([]),
        children: Box::new([]),
    };
    upsert_settings_element(pkg, "updateStylesOnOpen", Some(elem)).expect("set updateStylesOnOpen");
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
    let elem = OoxmlElement {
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
    upsert_settings_element(pkg, "attachedTemplate", Some(elem)).expect("insert attachedTemplate");
    if update_on_open {
        enable_update_styles_on_open(pkg);
    }
}

fn build_template_with_style(style_id: &str, color_hex: &str) -> OoxmlPackage {
    let mut store = TreePackageStore::new(embedded_default_normal_dotx());
    let mut def = StyleDefinition::new(StyleKind::Paragraph, style_id, style_id);
    def.based_on = Some("Normal".to_owned());
    def.r_pr = vec![OoxmlProperty::val("color", color_hex)];
    store
        .apply_style_op(StyleOp::CreateStyle(def))
        .expect("create template style");
    store.package().clone()
}

fn local_path_to_file_uri(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    if s.starts_with('/') {
        format!("file://{s}")
    } else {
        format!("file:///{s}")
    }
}

fn create_dir_escape_link(link: &Path, target: &Path) {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).expect("create unix symlink");
    }
    #[cfg(windows)]
    {
        match std::os::windows::fs::symlink_dir(target, link) {
            Ok(()) => {}
            Err(err)
                if err.kind() == std::io::ErrorKind::PermissionDenied
                    || err.raw_os_error() == Some(1314) =>
            {
                let output = std::process::Command::new("cmd")
                    .args(["/C", "mklink", "/J"])
                    .arg(link)
                    .arg(target)
                    .output()
                    .expect("spawn cmd mklink /J");
                assert!(
                    output.status.success(),
                    "mklink /J failed: stdout={}, stderr={}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            Err(err) => panic!("unexpected symlink_dir error: {err}"),
        }
    }
}

#[test]
fn update_styles_on_open_blocks_symlink_escape_from_trusted_dir() {
    let mut temp = TempDirGuard::new("symlink_escape");
    let trusted_dir = temp.path().join("trusted");
    let outside_dir = temp.path().join("outside");
    std::fs::create_dir_all(&trusted_dir).expect("create trusted_dir");
    std::fs::create_dir_all(&outside_dir).expect("create outside_dir");

    let secret_tpl = build_template_with_style("SecretOutsideStyle", "AA1122");
    let secret_path = outside_dir.join("secret.dotx");
    std::fs::write(&secret_path, secret_tpl.to_bytes().expect("zip secret")).expect("write secret");

    let link_sub = trusted_dir.join("link_sub");
    create_dir_escape_link(&link_sub, &outside_dir);
    temp.register_link(link_sub.clone());

    let escaped_target_path = link_sub.join("secret.dotx");
    assert!(
        escaped_target_path.exists(),
        "escape link must resolve at OS level"
    );

    let mut doc = OoxmlPackage::new_blank();
    let target_uri = local_path_to_file_uri(&escaped_target_path);
    attach_raw_template_target(&mut doc, &target_uri, true);

    let status = inspect_attached_template(&doc, &trusted_dir).expect("attached template status");
    assert_eq!(status.policy, TemplateTargetPolicy::AllowAutoUpdate);
    assert!(status.update_styles_on_open);

    let outcome =
        apply_attached_template_on_open(&mut doc, &trusted_dir, &ResourceLimits::DEFAULT, false)
            .expect("escape check returns Blocked");
    assert!(
        matches!(outcome, TemplateUpdateOutcome::Blocked { .. }),
        "expected Blocked, got {outcome:?}"
    );
    assert!(get_style(&doc, "SecretOutsideStyle").is_none());

    // Even with user_confirmed_local = true, a symlink/junction inside trusted_dir escaping outside must stay Blocked.
    let outcome_confirmed =
        apply_attached_template_on_open(&mut doc, &trusted_dir, &ResourceLimits::DEFAULT, true)
            .expect("escape check with confirmation still Blocked");
    assert!(
        matches!(outcome_confirmed, TemplateUpdateOutcome::Blocked { .. }),
        "expected Blocked even when confirmed, got {outcome_confirmed:?}"
    );
    assert!(get_style(&doc, "SecretOutsideStyle").is_none());

    // Also ensure load_or_default_normal_template blocks a Normal.dotx symlink/junction escape.
    let normal_escape_dir = temp.path().join("normal_trusted");
    std::fs::create_dir_all(&normal_escape_dir).expect("create normal_trusted");
    let normal_link = normal_escape_dir.join("Normal.dotx");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&secret_path, &normal_link).expect("symlink Normal.dotx");
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_file(&secret_path, &normal_link).is_err() {
            let link_dir = normal_escape_dir.join("sub");
            create_dir_escape_link(&link_dir, &outside_dir);
            temp.register_link(link_dir);
            let mut cfg = TemplatesConfig::with_dir(&normal_escape_dir);
            cfg.normal_template_filename = r"sub\secret.dotx".to_owned();
            assert!(matches!(
                load_or_default_normal_template(&cfg, &ResourceLimits::DEFAULT),
                Err(StoreError::Contract(EngineError::SecurityViolation(_)))
            ));
        } else {
            let cfg = TemplatesConfig::with_dir(&normal_escape_dir);
            assert!(matches!(
                load_or_default_normal_template(&cfg, &ResourceLimits::DEFAULT),
                Err(StoreError::Contract(EngineError::SecurityViolation(_)))
            ));
        }
    }
    #[cfg(unix)]
    {
        let cfg = TemplatesConfig::with_dir(&normal_escape_dir);
        assert!(matches!(
            load_or_default_normal_template(&cfg, &ResourceLimits::DEFAULT),
            Err(StoreError::Contract(EngineError::SecurityViolation(_)))
        ));
    }
}

#[test]
fn dotx_open_vs_edit_and_normal_dotx_omission_match_word() {
    let temp = TempDirGuard::new("open_vs_edit");
    let trusted_dir = temp.path().join("Templates");
    std::fs::create_dir_all(&trusted_dir).expect("create Templates dir");

    let normal = embedded_default_normal_dotx();
    assert_eq!(normal.package_kind(), PackageKind::Template);
    for style_id in [
        "Normal",
        "Heading1",
        "Heading2",
        "Heading3",
        "Title",
        "Subtitle",
        "ListParagraph",
        "Hyperlink",
        "TableGrid",
    ] {
        assert!(
            get_style(&normal, style_id).is_some(),
            "embedded Normal.dotx missing standard style `{style_id}`"
        );
    }
    assert_d9_roundtrip(&normal);

    // Missing Normal.dotx falls back to embedded_default_normal_dotx; present Normal.dotx loads from disk.
    let config = TemplatesConfig::with_dir(&trusted_dir);
    let (loaded_default, warnings) =
        load_or_default_normal_template(&config, &ResourceLimits::DEFAULT)
            .expect("load default normal");
    assert!(warnings.is_empty());
    assert_eq!(loaded_default.package_kind(), PackageKind::Template);

    let normal_path = trusted_dir.join("Normal.dotx");
    let from_normal = new_document_from_template(&normal, Some(&normal_path), true)
        .expect("new doc from global Normal.dotx");
    assert_eq!(from_normal.package_kind(), PackageKind::Document);
    assert!(inspect_attached_template(&from_normal, &trusted_dir).is_none());
    assert!(
        from_normal
            .relationships()
            .external_targets()
            .iter()
            .all(|r| r.rel_type != REL_TYPE_ATTACHED_TEMPLATE)
    );
    assert_d9_roundtrip(&from_normal);

    // source_path = None also omits <w:attachedTemplate>.
    let from_none_path =
        new_document_from_template(&normal, None, false).expect("new doc without path");
    assert!(inspect_attached_template(&from_none_path, &trusted_dir).is_none());
    assert_d9_roundtrip(&from_none_path);

    // Corporate .dotx with custom style -> new_document_from_template attaches file:/// rel.
    let corp_store = TreePackageStore::new(build_template_with_style("CorpStyle", "114488"));
    let corp_bytes = corp_store
        .package()
        .to_bytes()
        .expect("serialize corp dotx");
    let corp_path = trusted_dir.join("Corp Memo.dotx");
    std::fs::write(&corp_path, &corp_bytes).expect("write corp dotx");

    let (opened_tpl, open_warnings) =
        open_template_for_editing(&corp_bytes, &ResourceLimits::DEFAULT)
            .expect("open template for editing");
    assert!(open_warnings.is_empty());
    assert_eq!(opened_tpl.package_kind(), PackageKind::Template);
    assert_d9_roundtrip(&opened_tpl);

    let corp_doc = new_document_from_template(&opened_tpl, Some(&corp_path), false)
        .expect("new doc from corp dotx");
    assert_eq!(corp_doc.package_kind(), PackageKind::Document);
    assert!(get_style(&corp_doc, "CorpStyle").is_some());
    let status = inspect_attached_template(&corp_doc, &trusted_dir)
        .expect("corp doc should carry attachedTemplate");
    assert_eq!(status.policy, TemplateTargetPolicy::AllowAutoUpdate);
    assert!(status.raw_target.starts_with("file:///"));
    assert!(status.raw_target.contains("Corp%20Memo.dotx"));
    assert_d9_roundtrip(&corp_doc);

    // Passing PackageKind::Document to new_document_from_template fails with InvalidArgs.
    assert!(matches!(
        new_document_from_template(&corp_doc, Some(&corp_path), false),
        Err(StoreError::InvalidArgs(_))
    ));

    // open_template_for_editing rejects non-template .docx bytes.
    let doc_bytes = corp_doc.to_bytes().expect("serialize docx");
    assert!(open_template_for_editing(&doc_bytes, &ResourceLimits::DEFAULT).is_err());

    // convert_to_template flips main content type to Template and strips <w:attachedTemplate> + rel.
    let converted = convert_to_template(&corp_doc).expect("convert to template");
    assert_eq!(converted.package_kind(), PackageKind::Template);
    assert!(inspect_attached_template(&converted, &trusted_dir).is_none());
    assert!(
        converted
            .relationships()
            .external_targets()
            .iter()
            .all(|r| r.rel_type != REL_TYPE_ATTACHED_TEMPLATE)
    );
    assert_d9_roundtrip(&converted);

    // Custom Normal.dotx on disk overrides embedded default.
    let custom_normal = build_template_with_style("DiskNormalOnly", "223344");
    std::fs::write(&normal_path, custom_normal.to_bytes().expect("zip normal"))
        .expect("write Normal.dotx");
    let (loaded_disk, _) = load_or_default_normal_template(&config, &ResourceLimits::DEFAULT)
        .expect("load disk Normal.dotx");
    assert!(get_style(&loaded_disk, "DiskNormalOnly").is_some());

    let _ = default_templates_dir();
}

#[test]
fn macro_template_lifecycle_preserves_dotm_on_edit_and_strips_vba_for_new_doc_or_dotx() {
    use crate::opc::{CONTENT_TYPE_VBA_PROJECT, REL_TYPE_VBA_PROJECT};
    use crate::package_edit::{ensure_raw_part, has_vba_macros};

    let mut dotm = OoxmlPackage::new_blank_macro_template();
    let vba_id = PartId::new("word/vbaProject.bin").expect("vba part id");
    let main_id = dotm.main_part_id().clone();
    ensure_raw_part(
        &mut dotm,
        vba_id.clone(),
        CONTENT_TYPE_VBA_PROJECT,
        b"\xD0\xCF\x11\xE0DOTM_VBA".to_vec(),
    )
    .expect("attach vba");
    let _ = add_relationship(
        &mut dotm,
        Some(&main_id),
        REL_TYPE_VBA_PROJECT,
        "vbaProject.bin",
        TargetMode::Internal,
    )
    .expect("attach vba rel");
    let dotm_bytes = dotm.to_bytes().expect("serialize dotm");

    let (opened_edit, warnings) =
        open_template_for_editing(&dotm_bytes, &ResourceLimits::DEFAULT).expect("open dotm");
    assert!(warnings.is_empty());
    assert_eq!(opened_edit.package_kind(), PackageKind::MacroTemplate);
    assert!(has_vba_macros(&opened_edit));

    let temp = TempDirGuard::new("dotm_lifecycle");
    let dotm_path = temp.path().join("Corporate.dotm");
    let new_doc = new_document_from_template(&opened_edit, Some(&dotm_path), false)
        .expect("new doc from dotm");
    assert_eq!(new_doc.package_kind(), PackageKind::Document);
    assert!(!has_vba_macros(&new_doc));
    let attached = inspect_attached_template(&new_doc, temp.path())
        .expect("new doc from dotm attaches template");
    assert!(attached.raw_target.contains("Corporate.dotm"));

    let as_dotx = convert_to_template(&opened_edit).expect("convert dotm to dotx");
    assert_eq!(as_dotx.package_kind(), PackageKind::Template);
    assert!(!has_vba_macros(&as_dotx));

    let as_dotm = convert_to_macro_template(&opened_edit).expect("convert to macro template");
    assert_eq!(as_dotm.package_kind(), PackageKind::MacroTemplate);
    assert!(has_vba_macros(&as_dotm));
    assert_eq!(
        as_dotm.raw_part(&vba_id),
        Some(b"\xD0\xCF\x11\xE0DOTM_VBA".as_slice())
    );
}

#[test]
fn attached_template_round_trips_local_file_uri_and_blocks_unc_and_remote_updates() {
    let temp = TempDirGuard::new("trust_gate");
    let trusted_dir = temp.path().join("TrustedTemplates");
    let outside_dir = temp.path().join("Desktop");
    std::fs::create_dir_all(&trusted_dir).expect("create trusted");
    std::fs::create_dir_all(&outside_dir).expect("create outside");

    let trusted_tpl_path = trusted_dir.join("Corp.dotx");
    let outside_tpl_path = outside_dir.join("External.dotx");

    let tpl_v1 = build_template_with_style("CorpAccent", "0055AA");
    let tpl_v2 = {
        let mut s = TreePackageStore::new(tpl_v1.clone());
        s.apply_style_op(StyleOp::ModifyStyle {
            style_id: "CorpAccent".to_owned(),
            patch: StylePatch {
                r_pr: Some(vec![OoxmlProperty::val("color", "CC2200")]),
                ..Default::default()
            },
        })
        .expect("modify CorpAccent");
        s.package().clone()
    };
    std::fs::write(&trusted_tpl_path, tpl_v2.to_bytes().expect("zip v2")).expect("write v2");

    let outside_tpl = build_template_with_style("OutsideOnly", "778899");
    std::fs::write(
        &outside_tpl_path,
        outside_tpl.to_bytes().expect("zip outside"),
    )
    .expect("write outside");

    // 0) Document without attachedTemplate returns NoAttachedTemplate.
    let mut blank = OoxmlPackage::new_blank();
    assert_eq!(
        apply_attached_template_on_open(&mut blank, &trusted_dir, &ResourceLimits::DEFAULT, false)
            .expect("no attached template"),
        TemplateUpdateOutcome::NoAttachedTemplate
    );

    // 1) Local file:/// URI inside trusted_dir survives D9 round-trip verbatim and updates styles on open.
    let mut doc = new_document_from_template(&tpl_v1, Some(&trusted_tpl_path), false)
        .expect("new doc from tpl_v1");
    enable_update_styles_on_open(&mut doc);
    assert_d9_roundtrip(&doc);

    let bytes = doc.to_bytes().expect("serialize");
    let (mut reopened, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let outcome = apply_attached_template_on_open(
        &mut reopened,
        &trusted_dir,
        &ResourceLimits::DEFAULT,
        false,
    )
    .expect("auto update from trusted");
    assert!(matches!(
        outcome,
        TemplateUpdateOutcome::UpdatedFromTemplate { .. }
    ));
    let updated_style = get_style(&reopened, "CorpAccent").expect("CorpAccent present");
    assert!(updated_style.r_pr.iter().any(|p| {
        p.local_name == "color" && p.attributes.get("val").map(String::as_str) == Some("CC2200")
    }));
    assert_d9_roundtrip(&reopened);

    // 2) Outside trusted_dir -> RequiresUserConsent when false, UpdatedFromTemplate when true.
    let mut outside_doc = OoxmlPackage::new_blank();
    attach_raw_template_target(
        &mut outside_doc,
        &local_path_to_file_uri(&outside_tpl_path),
        true,
    );
    let prompt_outcome = apply_attached_template_on_open(
        &mut outside_doc,
        &trusted_dir,
        &ResourceLimits::DEFAULT,
        false,
    )
    .expect("prompt outcome");
    assert!(matches!(
        prompt_outcome,
        TemplateUpdateOutcome::RequiresUserConsent { .. }
    ));
    assert!(get_style(&outside_doc, "OutsideOnly").is_none());

    let confirmed_outcome = apply_attached_template_on_open(
        &mut outside_doc,
        &trusted_dir,
        &ResourceLimits::DEFAULT,
        true,
    )
    .expect("confirmed outcome");
    assert!(matches!(
        confirmed_outcome,
        TemplateUpdateOutcome::UpdatedFromTemplate { .. }
    ));
    assert!(get_style(&outside_doc, "OutsideOnly").is_some());

    // 3) UNC and HTTPS targets are immediately Blocked even when user_confirmed_local = true.
    for hostile_target in [
        r"\\evil\share\a.dotx",
        "https://evil.example/a.dotx",
        "file://evil-smb/share/a.dotx",
    ] {
        let mut hostile_doc = OoxmlPackage::new_blank();
        attach_raw_template_target(&mut hostile_doc, hostile_target, true);
        assert_d9_roundtrip(&hostile_doc);
        let blocked = apply_attached_template_on_open(
            &mut hostile_doc,
            &trusted_dir,
            &ResourceLimits::DEFAULT,
            true,
        )
        .expect("hostile target returns Blocked");
        assert!(
            matches!(blocked, TemplateUpdateOutcome::Blocked { .. }),
            "expected Blocked for `{hostile_target}`, got {blocked:?}"
        );
    }

    // 4) Missing updateStylesOnOpen skips update without reading disk.
    let mut disabled_doc =
        new_document_from_template(&tpl_v1, Some(&trusted_tpl_path), false).unwrap();
    let disabled_outcome = apply_attached_template_on_open(
        &mut disabled_doc,
        &trusted_dir,
        &ResourceLimits::DEFAULT,
        false,
    )
    .expect("disabled outcome");
    assert_eq!(disabled_outcome, TemplateUpdateOutcome::UpdateDisabled);

    // 5) Encrypted/invalid external template fails cleanly on open.
    let bad_tpl_path = trusted_dir.join("Corrupt.dotx");
    std::fs::write(
        &bad_tpl_path,
        [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1],
    )
    .expect("write OLE2 header");
    let mut bad_doc = OoxmlPackage::new_blank();
    attach_raw_template_target(&mut bad_doc, &local_path_to_file_uri(&bad_tpl_path), true);
    let err = apply_attached_template_on_open(
        &mut bad_doc,
        &trusted_dir,
        &ResourceLimits::DEFAULT,
        false,
    )
    .expect_err("encrypted template must fail");
    assert!(matches!(
        err,
        StoreError::Contract(EngineError::EncryptedDocumentUnsupported)
    ));

    // 6) Default-namespace <settings xmlns="..."> binds xmlns:r cleanly when attaching template.
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let default_settings_xml = format!(
        r#"<settings xmlns="{WML_NS}"><zoom xmlns:w="{WML_NS}" w:percent="100"/></settings>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        (
            "word/settings.xml".to_owned(),
            default_settings_xml.as_bytes(),
        ),
    ])
    .unwrap();
    let (mut default_ns_pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    attach_raw_template_target(
        &mut default_ns_pkg,
        &local_path_to_file_uri(&trusted_tpl_path),
        true,
    );
    let settings_id = settings_part_id(&default_ns_pkg).expect("settings id");
    let settings_root = &default_ns_pkg.part(&settings_id).unwrap().root;
    assert!(
        settings_root
            .namespace_bindings()
            .iter()
            .any(|b| b.prefix == "r" && b.namespace == XmlNamespace::Rels),
        "xmlns:r must be bound on <settings> root"
    );
    assert_d9_roundtrip(&default_ns_pkg);
}

#[test]
fn default_templates_dir_resolves_rocx_templates_across_platforms() {
    use std::ffi::OsString;

    assert_eq!(default_templates_dir_with_env(|_| None), None);
    assert_eq!(
        default_templates_dir_with_env(|_| Some(OsString::new())),
        None
    );

    let expected_suffix = Path::new("Rocx").join("Templates");
    if let Some(host_dir) = default_templates_dir() {
        assert!(
            host_dir.ends_with(&expected_suffix),
            "expected `{}` to end with `{}`",
            host_dir.display(),
            expected_suffix.display()
        );
    }

    #[cfg(target_os = "windows")]
    {
        let from_appdata = default_templates_dir_with_env(|k| match k {
            "APPDATA" => Some(OsString::from(r"C:\Users\alice\AppData\Roaming")),
            "USERPROFILE" => Some(OsString::from(r"C:\Users\ignored")),
            _ => None,
        })
        .expect("APPDATA resolves");
        assert_eq!(
            from_appdata,
            PathBuf::from(r"C:\Users\alice\AppData\Roaming\Rocx\Templates")
        );

        let from_userprofile = default_templates_dir_with_env(|k| match k {
            "APPDATA" => Some(OsString::new()),
            "USERPROFILE" => Some(OsString::from(r"C:\Users\alice")),
            _ => None,
        })
        .expect("USERPROFILE fallback resolves");
        assert_eq!(
            from_userprofile,
            PathBuf::from(r"C:\Users\alice\AppData\Roaming\Rocx\Templates")
        );
    }

    #[cfg(target_os = "macos")]
    {
        let mac = default_templates_dir_with_env(|k| {
            (k == "HOME").then(|| OsString::from("/Users/alice"))
        })
        .expect("HOME resolves");
        assert_eq!(
            mac,
            PathBuf::from("/Users/alice/Library/Application Support/Rocx/Templates")
        );
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let xdg = default_templates_dir_with_env(|k| match k {
            "XDG_DATA_HOME" => Some(OsString::from("/home/alice/.xdg-data")),
            "HOME" => Some(OsString::from("/home/ignored")),
            _ => None,
        })
        .expect("XDG_DATA_HOME resolves");
        assert_eq!(xdg, PathBuf::from("/home/alice/.xdg-data/Rocx/Templates"));

        let home_fallback = default_templates_dir_with_env(|k| match k {
            "XDG_DATA_HOME" => Some(OsString::new()),
            "HOME" => Some(OsString::from("/home/alice")),
            _ => None,
        })
        .expect("HOME fallback resolves");
        assert_eq!(
            home_fallback,
            PathBuf::from("/home/alice/.local/share/Rocx/Templates")
        );
    }
}

#[test]
fn apply_template_styles_and_page_setup_updates_pg_sz_doc_defaults_and_attached_rel() {
    let dir = TempDirGuard::new("apply_tpl_pg_sz");
    let en_tpl = super::embedded_default_normal_dotx_for_lang("en-US");
    let mut doc = new_document_from_template(&en_tpl, None, true).expect("blank en-US doc");

    let de_tpl = super::embedded_default_normal_dotx_for_lang("de");
    let de_path = dir.path().join("de").join("Normal.dotx");
    std::fs::create_dir_all(de_path.parent().unwrap()).unwrap();
    std::fs::write(&de_path, de_tpl.to_bytes().unwrap()).unwrap();

    let report =
        super::apply_template_styles_and_page_setup(&mut doc, &de_tpl, Some(&de_path), true)
            .expect("apply template styles and page setup");
    assert!(report.imported_doc_defaults);
    doc.validate_invariants().expect("doc invariants valid");

    let body = doc.main_part().root.children[0].as_element().expect("body");
    let sect = crate::styles::model::find_wml_child(body, "sectPr").expect("sectPr");
    let pg_sz = crate::styles::model::find_wml_child(sect, "pgSz").expect("pgSz");
    assert_eq!(pg_sz.wml_attr("w"), Some("11906"));
    assert_eq!(pg_sz.wml_attr("h"), Some("16838"));

    let attached = inspect_attached_template(&doc, dir.path()).expect("attached template");
    assert_eq!(attached.policy, TemplateTargetPolicy::AllowAutoUpdate);
    assert!(attached.raw_target.contains("de/Normal.dotx"));
}

fn build_master_with_subdoc_tracking_comments_and_people() -> OoxmlPackage {
    use crate::namespaces::RELS_NS;
    use crate::opc::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_PEOPLE, CONTENT_TYPE_THEME, REL_TYPE_COMMENTS,
        REL_TYPE_PEOPLE, REL_TYPE_SUBDOCUMENT, REL_TYPE_THEME,
    };

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
                <Override PartName="/word/people.xml" ContentType="{CONTENT_TYPE_PEOPLE}"/>
                <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
                <Override PartName="/word/theme/theme1.xml" ContentType="{CONTENT_TYPE_THEME}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_PEOPLE}" Target="people.xml"/>
                <Relationship Id="rId4" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
                <Relationship Id="rId5" Type="{REL_TYPE_THEME}" Target="theme/theme1.xml"/>
                <Relationship Id="rId6" Type="{REL_TYPE_SUBDOCUMENT}" Target="chapters/ch1.docx" TargetMode="External"/>
            </Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
                <w:body>
                    <w:p>
                        <w:pPr><w:pStyle w:val="Normal"/></w:pPr>
                        <w:r><w:t>Body text</w:t><w:commentReference w:id="5"/></w:r>
                        <w:ins w:id="1" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:t>Added</w:t></w:r></w:ins>
                    </w:p>
                    <w:p><w:subDoc r:id="rId6"/></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="SharedHeading"><w:name w:val="SharedHeading"/><w:rPr><w:color w:val="111111"/></w:rPr></w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml">
                <w:comment w:id="5" w:author="Alice"><w:p w14:paraId="55550001"><w:r><w:t>Review note</w:t></w:r></w:p></w:comment>
            </w:comments>"#
    );
    let people = r#"<w15:people xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"><w15:person w15:author="Alice"/></w15:people>"#;
    let theme = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="OldDocTheme"><a:themeElements/></a:theme>"#;

    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/people.xml".to_owned(), people.as_bytes()),
        ("word/comments.xml".to_owned(), comments.as_bytes()),
        ("word/theme/theme1.xml".to_owned(), theme.as_bytes()),
    ])
    .unwrap();
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

fn build_source_with_theme_and_style(
    kind: PackageKind,
    theme_name: &str,
    style_id: &str,
    color_hex: &str,
    pg_w: i32,
    pg_h: i32,
) -> OoxmlPackage {
    use crate::opc::{CONTENT_TYPE_THEME, REL_TYPE_THEME};

    let main_ct = kind.main_content_type();
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{main_ct}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/theme/theme1.xml" ContentType="{CONTENT_TYPE_THEME}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_THEME}" Target="theme/theme1.xml"/>
            </Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Source</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="{pg_w}" w:h="{pg_h}"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="24"/></w:rPr></w:rPrDefault></w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="{style_id}"><w:name w:val="{style_id}"/><w:rPr><w:color w:val="{color_hex}"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="BrandAccent"><w:name w:val="BrandAccent"/><w:rPr><w:color w:val="AA00BB"/></w:rPr></w:style>
            </w:styles>"#
    );
    let theme = format!(
        r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="{theme_name}"><a:themeElements/></a:theme>"#
    );

    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/theme/theme1.xml".to_owned(), theme.as_bytes()),
    ])
    .unwrap();
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

fn theme_name_in_package(pkg: &OoxmlPackage) -> Option<String> {
    let rel = pkg
        .relationships()
        .for_owner(Some(pkg.main_part_id()))
        .iter()
        .find(|r| {
            r.rel_type == crate::opc::REL_TYPE_THEME && r.target_mode == TargetMode::Internal
        })?;
    let part_id = rel.resolved_target.as_ref()?;
    let part = pkg.part(part_id)?;
    part.root
        .attr(&XmlNamespace::None, "name")
        .map(str::to_owned)
}

fn settings_has_child(pkg: &OoxmlPackage, local_name: &str) -> bool {
    let Some(settings_id) = settings_part_id(pkg) else {
        return false;
    };
    let Some(part) = pkg.part(&settings_id) else {
        return false;
    };
    part.root
        .children
        .iter()
        .filter_map(crate::tree::OoxmlNode::as_element)
        .any(|e| e.is_wml(local_name))
}

#[test]
fn template_apply_options_defaults_match_specification() {
    let opts = super::TemplateApplyOptions::default();
    assert!(opts.overwrite_existing_styles);
    assert!(opts.import_doc_defaults);
    assert!(opts.copy_theme);
    assert!(!opts.apply_page_setup);
    assert!(opts.attach_template_rel);
    assert_eq!(opts.update_styles_on_open, None);
}

#[test]
fn apply_template_package_with_options_dotx_updates_styles_theme_page_setup_and_preserves_subdoc_tracking_comments_people()
 {
    let dir = TempDirGuard::new("apply_dotx_with_opts");
    let tpl = build_source_with_theme_and_style(
        PackageKind::Template,
        "CorporateTheme",
        "SharedHeading",
        "224466",
        11906,
        16838,
    );
    let tpl_path = dir.path().join("Corporate.dotx");
    std::fs::write(&tpl_path, tpl.to_bytes().unwrap()).unwrap();

    let mut doc = build_master_with_subdoc_tracking_comments_and_people();
    let opts = super::TemplateApplyOptions {
        overwrite_existing_styles: true,
        import_doc_defaults: true,
        copy_theme: true,
        apply_page_setup: true,
        attach_template_rel: true,
        update_styles_on_open: Some(true),
    };

    let report = super::apply_template_package_with_options(&mut doc, &tpl, Some(&tpl_path), &opts)
        .expect("apply dotx with options");
    assert!(report.imported_doc_defaults);
    assert!(
        report
            .imported_style_ids
            .iter()
            .any(|id| id == "SharedHeading")
    );
    assert!(
        report
            .imported_style_ids
            .iter()
            .any(|id| id == "BrandAccent")
    );
    doc.validate_invariants().expect("doc invariants valid");
    assert_d9_roundtrip(&doc);

    // Style overwritten & new style added.
    let shared = get_style(&doc, "SharedHeading").expect("SharedHeading present");
    assert!(shared.r_pr.iter().any(|p| p.local_name == "color"
        && p.attributes.get("val").map(String::as_str) == Some("224466")));
    assert!(get_style(&doc, "BrandAccent").is_some());

    // Theme replaced without leaving orphaned theme parts.
    assert_eq!(
        theme_name_in_package(&doc).as_deref(),
        Some("CorporateTheme")
    );
    let theme_part_count = doc
        .parts()
        .values()
        .filter(|p| p.content_type == crate::opc::CONTENT_TYPE_THEME)
        .count();
    assert_eq!(theme_part_count, 1);

    // Page setup updated.
    let body = doc.main_part().root.children[0].as_element().expect("body");
    let sect = crate::styles::model::find_wml_child(body, "sectPr").expect("sectPr");
    let pg_sz = crate::styles::model::find_wml_child(sect, "pgSz").expect("pgSz");
    assert_eq!(pg_sz.wml_attr("w"), Some("11906"));
    assert_eq!(pg_sz.wml_attr("h"), Some("16838"));

    // Attached template & updateStylesOnOpen written while preserving trackRevisions.
    let attached = inspect_attached_template(&doc, dir.path()).expect("attachedTemplate");
    assert_eq!(attached.policy, TemplateTargetPolicy::AllowAutoUpdate);
    assert!(attached.update_styles_on_open);
    assert!(settings_has_child(&doc, "trackRevisions"));
    assert!(settings_has_child(&doc, "updateStylesOnOpen"));

    // Preserves <w:subDoc>, tracked <w:ins>, word/comments.xml, and word/people.xml.
    let serialized_doc = crate::serialize::serialize_ooxml_part(doc.main_part()).unwrap();
    let doc_xml = std::str::from_utf8(&serialized_doc).unwrap();
    assert!(doc_xml.contains("<w:subDoc"));
    assert!(doc_xml.contains("<w:ins"));
    assert!(doc_xml.contains("Added"));

    let subdoc_rels: Vec<_> = doc
        .relationships()
        .for_owner(Some(doc.main_part_id()))
        .iter()
        .filter(|r| r.rel_type == crate::opc::REL_TYPE_SUBDOCUMENT)
        .collect();
    assert_eq!(subdoc_rels.len(), 1);
    assert_eq!(subdoc_rels[0].raw_target, "chapters/ch1.docx");

    let comments_id = rocx_contracts::PartId::new("word/comments.xml").unwrap();
    let people_id = rocx_contracts::PartId::new("word/people.xml").unwrap();
    assert!(doc.part(&comments_id).is_some());
    assert!(doc.part(&people_id).is_some());
}

#[test]
fn apply_template_package_with_options_master_docx_copies_styles_and_theme_without_attaching_docx()
{
    let dir = TempDirGuard::new("sync_master_docx");
    let master = build_source_with_theme_and_style(
        PackageKind::Document,
        "MasterTheme",
        "SharedHeading",
        "CC3300",
        11906,
        16838,
    );
    let master_path = dir.path().join("Master.docx");
    std::fs::write(&master_path, master.to_bytes().unwrap()).unwrap();

    let mut doc = build_master_with_subdoc_tracking_comments_and_people();
    let opts = super::TemplateApplyOptions {
        overwrite_existing_styles: true,
        import_doc_defaults: true,
        copy_theme: true,
        apply_page_setup: false,
        attach_template_rel: true,
        update_styles_on_open: None,
    };

    super::apply_template_package_with_options(&mut doc, &master, Some(&master_path), &opts)
        .expect("sync from master docx");
    doc.validate_invariants().expect("doc invariants valid");
    assert_d9_roundtrip(&doc);

    let shared = get_style(&doc, "SharedHeading").expect("SharedHeading overwritten");
    assert!(shared.r_pr.iter().any(|p| p.local_name == "color"
        && p.attributes.get("val").map(String::as_str) == Some("CC3300")));
    assert_eq!(theme_name_in_package(&doc).as_deref(), Some("MasterTheme"));
    // .docx source must NOT be attached as <w:attachedTemplate>.
    assert!(inspect_attached_template(&doc, dir.path()).is_none());
    assert!(!settings_has_child(&doc, "attachedTemplate"));
    // apply_page_setup == false keeps original Letter page size.
    let body = doc.main_part().root.children[0].as_element().expect("body");
    let sect = crate::styles::model::find_wml_child(body, "sectPr").expect("sectPr");
    let pg_sz = crate::styles::model::find_wml_child(sect, "pgSz").expect("pgSz");
    assert_eq!(pg_sz.wml_attr("w"), Some("12240"));
    assert_eq!(pg_sz.wml_attr("h"), Some("15840"));
}

#[test]
fn apply_template_package_with_options_toggle_combinations_respect_overwrite_theme_and_strip_update_on_open()
 {
    let dir = TempDirGuard::new("toggle_combos");
    let tpl = build_source_with_theme_and_style(
        PackageKind::Template,
        "NewThemeShouldNotCopy",
        "SharedHeading",
        "998877",
        11906,
        16838,
    );
    let tpl_path = dir.path().join("Toggle.dotx");
    std::fs::write(&tpl_path, tpl.to_bytes().unwrap()).unwrap();

    let mut doc = build_master_with_subdoc_tracking_comments_and_people();
    enable_update_styles_on_open(&mut doc);
    assert!(settings_has_child(&doc, "updateStylesOnOpen"));

    let opts = super::TemplateApplyOptions {
        overwrite_existing_styles: false,
        import_doc_defaults: false,
        copy_theme: false,
        apply_page_setup: false,
        attach_template_rel: false,
        update_styles_on_open: Some(false),
    };

    let report = super::apply_template_package_with_options(&mut doc, &tpl, Some(&tpl_path), &opts)
        .expect("apply with toggles off");
    doc.validate_invariants().expect("doc invariants valid");
    assert_d9_roundtrip(&doc);

    assert!(!report.imported_doc_defaults);
    assert!(
        report
            .skipped_style_ids
            .iter()
            .any(|id| id == "SharedHeading")
    );
    assert!(
        report
            .imported_style_ids
            .iter()
            .any(|id| id == "BrandAccent")
    );

    // Existing SharedHeading keeps original color 111111.
    let shared = get_style(&doc, "SharedHeading").expect("SharedHeading kept");
    assert!(shared.r_pr.iter().any(|p| p.local_name == "color"
        && p.attributes.get("val").map(String::as_str) == Some("111111")));

    // copy_theme = false keeps OldDocTheme.
    assert_eq!(theme_name_in_package(&doc).as_deref(), Some("OldDocTheme"));

    // attach_template_rel = false does not attach template.
    assert!(inspect_attached_template(&doc, dir.path()).is_none());

    // update_styles_on_open = Some(false) removes <w:updateStylesOnOpen/> while keeping <w:trackRevisions/>.
    assert!(!settings_has_child(&doc, "updateStylesOnOpen"));
    assert!(settings_has_child(&doc, "trackRevisions"));
}

#[test]
fn copy_theme_part_adds_missing_theme_copies_nested_rels_and_cleans_stale_targets() {
    use crate::opc::{CONTENT_TYPE_THEME, REL_TYPE_IMAGE, REL_TYPE_THEME};

    let mut target = OoxmlPackage::new_blank();
    // Source with theme + nested image relationship on theme1.xml.
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Default Extension="png" ContentType="image/png"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/theme/theme1.xml" ContentType="{CONTENT_TYPE_THEME}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_THEME}" Target="theme/theme1.xml"/></Relationships>"#
    );
    let theme_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="../media/theme_bg.png"/></Relationships>"#
    );
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let theme = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="ImgTheme"><a:themeElements/></a:theme>"#;
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        (
            "word/theme/_rels/theme1.xml.rels".to_owned(),
            theme_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/theme/theme1.xml".to_owned(), theme.as_bytes()),
        ("word/media/theme_bg.png".to_owned(), b"png-bytes"),
    ])
    .unwrap();
    let source_with_img = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;

    // 1) Target has no theme initially -> copies theme1.xml + theme_bg.png.
    let touched = super::copy_theme_part(&source_with_img, &mut target).expect("copy theme");
    assert!(
        touched
            .iter()
            .any(|p| p.as_str() == "word/theme/theme1.xml")
    );
    target
        .validate_invariants()
        .expect("target valid after add");
    assert_eq!(theme_name_in_package(&target).as_deref(), Some("ImgTheme"));
    let bg_id = rocx_contracts::PartId::new("word/media/theme_bg.png").unwrap();
    assert_eq!(target.raw_part(&bg_id), Some(b"png-bytes".as_slice()));

    // 2) Replace with a theme that has NO child relationships -> stale theme_bg.png removed cleanly.
    let plain_theme_source = build_source_with_theme_and_style(
        PackageKind::Template,
        "PlainTheme",
        "Normal",
        "000000",
        12240,
        15840,
    );
    super::copy_theme_part(&plain_theme_source, &mut target).expect("replace with plain theme");
    target
        .validate_invariants()
        .expect("target valid after replace");
    assert_eq!(
        theme_name_in_package(&target).as_deref(),
        Some("PlainTheme")
    );
    assert!(target.raw_part(&bg_id).is_none());

    // 3) Source without theme is a no-op.
    let blank_no_theme = OoxmlPackage::new_blank();
    let noop_touched = super::copy_theme_part(&blank_no_theme, &mut target).expect("noop");
    assert!(noop_touched.is_empty());
    assert_eq!(
        theme_name_in_package(&target).as_deref(),
        Some("PlainTheme")
    );
}

#[test]
fn set_update_styles_on_open_handles_absent_and_present_settings_without_clobbering() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();
    let mut no_settings = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    assert!(settings_part_id(&no_settings).is_none());

    // Disabling when word/settings.xml does not exist must not create word/settings.xml.
    let _ = super::set_update_styles_on_open(&mut no_settings, false).expect("disable on absent");
    assert!(settings_part_id(&no_settings).is_none());

    // Enabling creates word/settings.xml and sets <w:updateStylesOnOpen/>.
    let settings_id = super::set_update_styles_on_open(&mut no_settings, true).expect("enable");
    assert!(no_settings.part(&settings_id).is_some());
    assert!(settings_has_child(&no_settings, "updateStylesOnOpen"));
    no_settings
        .validate_invariants()
        .expect("valid after enable");

    // Preserve sibling settings elements when toggling updateStylesOnOpen on and off.
    let mut rich = build_master_with_subdoc_tracking_comments_and_people();
    let _ = super::set_update_styles_on_open(&mut rich, true).expect("enable on rich");
    assert!(settings_has_child(&rich, "updateStylesOnOpen"));
    assert!(settings_has_child(&rich, "trackRevisions"));

    let _ = super::set_update_styles_on_open(&mut rich, false).expect("disable on rich");
    assert!(!settings_has_child(&rich, "updateStylesOnOpen"));
    assert!(settings_has_child(&rich, "trackRevisions"));
    rich.validate_invariants()
        .expect("rich valid after disable");
}
