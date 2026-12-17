use super::*;

#[test]
fn docx_codec_roundtrips_d9_fingerprint_and_semantic_digest() {
    let pkg = build_multipart_package(PackageKind::Document);
    let ctx = export_ctx(&pkg);
    let artifact =
        DocumentExporter::export(&DocxCodec, &ctx, &ExportOptions::default()).expect("export docx");
    assert_eq!(artifact.format, FormatId::Docx);
    assert!(artifact.warnings.is_empty());
    assert!(artifact.sidecar_media.is_empty());

    let imported = DocumentImporter::import(&DocxCodec, &artifact.bytes, &ImportOptions::default())
        .expect("import docx");
    assert_eq!(imported.format, FormatId::Docx);
    assert!(!imported.lossy_source);
    assert!(imported.warnings.is_empty());
    assert_eq!(imported.package.package_kind(), PackageKind::Document);

    assert_eq!(
        pkg.parts().keys().collect::<Vec<_>>(),
        imported.package.parts().keys().collect::<Vec<_>>()
    );
    for (part_id, part) in pkg.parts() {
        let reopened_part = imported
            .package
            .part(part_id)
            .expect("reopened package missing modeled part");
        assert_eq!(
            canonical_ooxml_fingerprint(part),
            canonical_ooxml_fingerprint(reopened_part),
            "D9 fingerprint mismatch for {}",
            part_id.as_str()
        );
    }
    assert!(
        diff_semantic_digests(&semantic_digest(&pkg), &semantic_digest(&imported.package))
            .is_empty()
    );
    assert_eq!(pkg.raw_parts(), imported.package.raw_parts());
}

#[test]
fn dotx_open_as_new_vs_edit_template_semantics() {
    let tpl = build_multipart_package(PackageKind::Template);
    let ctx = export_ctx(&tpl);
    let artifact =
        DocumentExporter::export(&DotxCodec, &ctx, &ExportOptions::default()).expect("export dotx");
    assert_eq!(artifact.format, FormatId::Dotx);

    let trusted_dir = if cfg!(windows) {
        Path::new(r"C:\Templates")
    } else {
        Path::new("/tmp/Templates")
    };
    let template_path = trusted_dir.join("Corp Memo.dotx");

    let open_new_opts = ImportOptions {
        template_open_mode: TemplateOpenMode::OpenAsNewDocument,
        source_path: Some(template_path.clone()),
        is_global_normal: false,
        ..ImportOptions::default()
    };
    let as_new = DocumentImporter::import(&DotxCodec, &artifact.bytes, &open_new_opts)
        .expect("open dotx as new document");
    assert_eq!(as_new.format, FormatId::Dotx);
    assert!(!as_new.lossy_source);
    assert_eq!(as_new.package.package_kind(), PackageKind::Document);
    assert!(has_attached_template_element(&as_new.package));
    let status = inspect_attached_template(&as_new.package, trusted_dir)
        .expect("attached template metadata present");
    assert!(status.raw_target.starts_with("file:///"));
    assert!(status.raw_target.contains("Corp%20Memo.dotx"));

    let global_normal_opts = ImportOptions {
        template_open_mode: TemplateOpenMode::OpenAsNewDocument,
        source_path: Some(template_path),
        is_global_normal: true,
        ..ImportOptions::default()
    };
    let from_normal = DocumentImporter::import(&DotxCodec, &artifact.bytes, &global_normal_opts)
        .expect("open global Normal.dotx as new document");
    assert_eq!(from_normal.format, FormatId::Dotx);
    assert!(!from_normal.lossy_source);
    assert_eq!(from_normal.package.package_kind(), PackageKind::Document);
    assert!(!has_attached_template_element(&from_normal.package));

    let edit_opts = ImportOptions {
        template_open_mode: TemplateOpenMode::EditTemplate,
        ..ImportOptions::default()
    };
    let as_edit = DocumentImporter::import(&DotxCodec, &artifact.bytes, &edit_opts)
        .expect("open dotx for editing");
    assert_eq!(as_edit.format, FormatId::Dotx);
    assert!(!as_edit.lossy_source);
    assert_eq!(as_edit.package.package_kind(), PackageKind::Template);
}

#[test]
fn ole2_encrypted_container_rejected_with_encrypted_error() {
    let opts = ImportOptions::default();

    let docx_err =
        DocumentImporter::import(&DocxCodec, OLE2_HEADER, &opts).expect_err("OLE2 docx must fail");
    assert!(docx_err.is_encrypted_document());
    assert_eq!(
        docx_err,
        IoError::Engine(EngineError::EncryptedDocumentUnsupported)
    );

    let dotx_err =
        DocumentImporter::import(&DotxCodec, OLE2_HEADER, &opts).expect_err("OLE2 dotx must fail");
    assert!(dotx_err.is_encrypted_document());
    assert_eq!(
        dotx_err,
        IoError::Engine(EngineError::EncryptedDocumentUnsupported)
    );

    let registry = FormatRegistry::with_builtin_codecs();
    for ext in ["docx", "dotx"] {
        let err = registry
            .import_with_auto_detect(OLE2_HEADER, Some(ext), None, &opts)
            .expect_err("registry must reject OLE2 container");
        assert!(err.is_encrypted_document());
    }
}

#[test]
fn dotx_exporter_strips_attached_template_and_sets_template_content_type() {
    let tpl = OoxmlPackage::new_blank_template();
    let tpl_bytes = tpl.to_bytes().expect("serialize template");
    let source_path = if cfg!(windows) {
        Path::new(r"C:\Templates\Attached.dotx").to_path_buf()
    } else {
        Path::new("/tmp/Templates/Attached.dotx").to_path_buf()
    };
    let doc_from_tpl = DocumentImporter::import(
        &DotxCodec,
        &tpl_bytes,
        &ImportOptions {
            template_open_mode: TemplateOpenMode::OpenAsNewDocument,
            source_path: Some(source_path),
            is_global_normal: false,
            ..ImportOptions::default()
        },
    )
    .expect("create doc with attachedTemplate")
    .package;
    assert_eq!(doc_from_tpl.package_kind(), PackageKind::Document);
    assert!(has_attached_template_element(&doc_from_tpl));

    let ctx = export_ctx(&doc_from_tpl);
    let exported = DocumentExporter::export(&DotxCodec, &ctx, &ExportOptions::default())
        .expect("export doc as dotx");
    assert_eq!(exported.format, FormatId::Dotx);

    let reopened = DocumentImporter::import(
        &DotxCodec,
        &exported.bytes,
        &ImportOptions {
            template_open_mode: TemplateOpenMode::EditTemplate,
            ..ImportOptions::default()
        },
    )
    .expect("reopen exported dotx");
    assert_eq!(reopened.package.package_kind(), PackageKind::Template);
    assert!(!has_attached_template_element(&reopened.package));
    assert!(
        reopened
            .package
            .relationships()
            .external_targets()
            .iter()
            .all(|rel| rel.rel_type != REL_TYPE_ATTACHED_TEMPLATE)
    );
    reopened
        .package
        .validate_invariants()
        .expect("valid template invariants");
}

#[test]
fn docx_normalizes_template_content_type_while_dotx_rejects_document() {
    let tpl = build_multipart_package(PackageKind::Template);
    let tpl_bytes = tpl.to_bytes().expect("serialize template");
    let docx_from_tpl = DocumentImporter::import(&DocxCodec, &tpl_bytes, &ImportOptions::default())
        .expect("DocxCodec normalizes template.main+xml to Document");
    assert_eq!(docx_from_tpl.package.package_kind(), PackageKind::Document);
    assert_eq!(docx_from_tpl.warnings.len(), 1);
    assert_eq!(docx_from_tpl.warnings[0].kind, ImportWarningKind::Repair);
    assert!(
        diff_semantic_digests(
            &semantic_digest(&tpl),
            &semantic_digest(&docx_from_tpl.package)
        )
        .is_empty()
    );
    let zero_warn_import = DocumentImporter::import(
        &DocxCodec,
        &tpl_bytes,
        &ImportOptions {
            limits: ResourceLimits {
                max_warnings: 0,
                ..ResourceLimits::DEFAULT
            },
            ..ImportOptions::default()
        },
    )
    .expect("DocxCodec respects max_warnings=0 when normalizing template");
    assert!(zero_warn_import.warnings.is_empty());

    let doc = build_multipart_package(PackageKind::Document);
    let doc_bytes = doc.to_bytes().expect("serialize document");
    let dotx_err = DocumentImporter::import(&DotxCodec, &doc_bytes, &ImportOptions::default())
        .expect_err("DotxCodec must reject mislabeled Document package");
    assert!(matches!(dotx_err, IoError::Store(_)));

    // Docx exporter given a Template exports a cloned package with Document content type.
    let ctx = export_ctx(&tpl);
    let exported = DocumentExporter::export(&DocxCodec, &ctx, &ExportOptions::default())
        .expect("DocxCodec exports template clone as Document");
    assert_eq!(exported.format, FormatId::Docx);
    assert_eq!(tpl.package_kind(), PackageKind::Template);

    let reopened = DocumentImporter::import(&DocxCodec, &exported.bytes, &ImportOptions::default())
        .expect("reopen template exported as docx");
    assert_eq!(reopened.package.package_kind(), PackageKind::Document);
    assert!(reopened.warnings.is_empty());
    assert!(
        diff_semantic_digests(&semantic_digest(&tpl), &semantic_digest(&reopened.package))
            .is_empty()
    );
}

#[test]
fn ooxml_codecs_enforce_cancellation_limits_and_builtin_registry_wiring() {
    let registry = FormatRegistry::with_builtin_codecs();
    let expected_caps = CodecCapabilities {
        can_import: true,
        can_export: true,
        lossy_import: false,
        lossy_export: false,
    };
    assert_eq!(registry.capabilities(&FormatId::Docx), expected_caps);
    assert_eq!(registry.capabilities(&FormatId::Dotx), expected_caps);

    let doc = OoxmlPackage::new_blank();
    let doc_bytes = registry
        .export_bytes(
            &FormatId::Docx,
            &export_ctx(&doc),
            &ExportOptions::default(),
        )
        .expect("registry docx export")
        .bytes;
    let auto_doc = registry
        .import_with_auto_detect(&doc_bytes, None, None, &ImportOptions::default())
        .expect("registry auto-detect docx");
    assert_eq!(auto_doc.format, FormatId::Docx);
    assert_eq!(auto_doc.package.package_kind(), PackageKind::Document);

    let tpl = OoxmlPackage::new_blank_template();
    let tpl_bytes = registry
        .export_bytes(
            &FormatId::Dotx,
            &export_ctx(&tpl),
            &ExportOptions::default(),
        )
        .expect("registry dotx export")
        .bytes;
    let auto_tpl = registry
        .import_with_auto_detect(&tpl_bytes, Some("dotx"), None, &ImportOptions::default())
        .expect("registry auto-detect dotx");
    assert_eq!(auto_tpl.format, FormatId::Dotx);
    assert_eq!(auto_tpl.package.package_kind(), PackageKind::Document);

    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let cancel_import = ImportOptions {
        cancel: cancelled.clone(),
        ..ImportOptions::default()
    };
    let cancel_export = ExportOptions {
        cancel: cancelled,
        ..ExportOptions::default()
    };
    assert_eq!(
        DocumentImporter::import(&DocxCodec, &doc_bytes, &cancel_import).unwrap_err(),
        IoError::Cancelled
    );
    assert_eq!(
        DocumentImporter::import(&DotxCodec, &tpl_bytes, &cancel_import).unwrap_err(),
        IoError::Cancelled
    );
    assert_eq!(
        DocumentExporter::export(&DocxCodec, &export_ctx(&doc), &cancel_export).unwrap_err(),
        IoError::Cancelled
    );
    assert_eq!(
        DocumentExporter::export(&DotxCodec, &export_ctx(&tpl), &cancel_export).unwrap_err(),
        IoError::Cancelled
    );

    let tiny_limits = ResourceLimits {
        max_package_bytes: 4,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        DocumentImporter::import(
            &DocxCodec,
            &doc_bytes,
            &ImportOptions {
                limits: tiny_limits,
                ..ImportOptions::default()
            }
        ),
        Err(IoError::LimitExceeded(_))
    ));
    assert!(matches!(
        DocumentImporter::import(
            &DotxCodec,
            &tpl_bytes,
            &ImportOptions {
                limits: tiny_limits,
                ..ImportOptions::default()
            }
        ),
        Err(IoError::LimitExceeded(_))
    ));
    assert!(matches!(
        DocumentExporter::export(
            &DocxCodec,
            &export_ctx(&doc),
            &ExportOptions {
                limits: tiny_limits,
                ..ExportOptions::default()
            }
        ),
        Err(IoError::LimitExceeded(_))
    ));
    assert!(matches!(
        DocumentExporter::export(
            &DotxCodec,
            &export_ctx(&tpl),
            &ExportOptions {
                limits: tiny_limits,
                ..ExportOptions::default()
            }
        ),
        Err(IoError::LimitExceeded(_))
    ));
}

#[test]
fn strict_ooxml_export_preserve_upgrade_and_downgrade_roundtrip() {
    use rocx_store::{OoxmlConformance, WML_NS, read_zip_bounded};

    let trans_zip = build_legacy_transitional_fixture();
    let imported_trans =
        DocumentImporter::import(&DocxCodec, &trans_zip, &ImportOptions::default())
            .expect("import transitional");
    assert_eq!(
        imported_trans.package.conformance(),
        OoxmlConformance::Transitional
    );

    // 1. Default (`Preserve`) keeps Transitional package Transitional with zero warnings.
    let preserved_trans = DocumentExporter::export(
        &DocxCodec,
        &export_ctx(&imported_trans.package),
        &ExportOptions::default(),
    )
    .expect("preserve transitional");
    assert!(preserved_trans.warnings.is_empty());
    assert!(preserved_trans.diagnostics.is_empty());
    let preserved_zip = read_zip_bounded(&preserved_trans.bytes, &ResourceLimits::DEFAULT).unwrap();
    let preserved_doc =
        std::str::from_utf8(&preserved_zip.get("word/document.xml").unwrap().bytes).unwrap();
    assert!(preserved_doc.contains(WML_NS));
    assert!(!preserved_doc.contains("purl.oclc.org"));

    // 2. Explicit `Strict` export upgrades Transitional -> Strict, normalizes dates, and drops
    //    Transitional legacy attributes with Loss warnings + diagnostics.
    let strict_opts = ExportOptions {
        ooxml_conformance: OoxmlExportConformance::Strict,
        ..ExportOptions::default()
    };
    let exported_strict = DocumentExporter::export(
        &DocxCodec,
        &export_ctx(&imported_trans.package),
        &strict_opts,
    )
    .expect("explicit strict export");
    assert!(
        exported_strict
            .warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("tblLook"))
    );
    assert!(
            exported_strict
                .warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("cryptAlgorithmClass"))
        );
    assert!(!exported_strict.diagnostics.is_empty());

    let strict_zip = read_zip_bounded(&exported_strict.bytes, &ResourceLimits::DEFAULT).unwrap();
    let strict_rels = std::str::from_utf8(&strict_zip.get("_rels/.rels").unwrap().bytes).unwrap();
    assert!(
        strict_rels
            .contains("http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument")
    );
    let strict_doc =
        std::str::from_utf8(&strict_zip.get("word/document.xml").unwrap().bytes).unwrap();
    assert!(strict_doc.contains("http://purl.oclc.org/ooxml/wordprocessingml/main"));
    assert!(strict_doc.contains(r#"w:conformance="strict""#));
    assert!(strict_doc.contains(r#"w:date="2026-06-01T12:30:00Z""#));
    assert!(!strict_doc.contains(r#"w:val="04A0""#));
    let strict_settings =
        std::str::from_utf8(&strict_zip.get("word/settings.xml").unwrap().bytes).unwrap();
    assert!(!strict_settings.contains("cryptAlgorithmClass"));
    assert!(!strict_settings.contains("w:hash="));
}

#[test]
fn strict_ooxml_lossless_upgrade_downgrade_and_dotx_preserve() {
    use rocx_store::{OoxmlConformance, read_zip_bounded};

    let clean_pkg = build_multipart_package(PackageKind::Document);
    let strict_opts = ExportOptions {
        ooxml_conformance: OoxmlExportConformance::Strict,
        ..ExportOptions::default()
    };
    let clean_strict = DocumentExporter::export(&DocxCodec, &export_ctx(&clean_pkg), &strict_opts)
        .expect("clean strict export");
    assert!(clean_strict.warnings.is_empty());
    assert!(clean_strict.diagnostics.is_empty());

    let imported_strict =
        DocumentImporter::import(&DocxCodec, &clean_strict.bytes, &ImportOptions::default())
            .expect("reimport clean strict");
    assert_eq!(
        imported_strict.package.conformance(),
        OoxmlConformance::Strict
    );
    assert!(
        diff_semantic_digests(
            &semantic_digest(&clean_pkg),
            &semantic_digest(&imported_strict.package)
        )
        .is_empty()
    );

    let preserved_strict = DocumentExporter::export(
        &DocxCodec,
        &export_ctx(&imported_strict.package),
        &ExportOptions::default(),
    )
    .expect("preserve strict");
    assert!(preserved_strict.warnings.is_empty());
    let preserved_zip =
        read_zip_bounded(&preserved_strict.bytes, &ResourceLimits::DEFAULT).unwrap();
    let preserved_doc =
        std::str::from_utf8(&preserved_zip.get("word/document.xml").unwrap().bytes).unwrap();
    assert!(preserved_doc.contains("http://purl.oclc.org/ooxml/wordprocessingml/main"));
    assert!(preserved_doc.contains(r#"w:conformance="strict""#));

    // Explicit `Transitional` downgrade on Strict package produces Transitional output.
    let downgrade_opts = ExportOptions {
        ooxml_conformance: OoxmlExportConformance::Transitional,
        ..ExportOptions::default()
    };
    let downgraded = DocumentExporter::export(
        &DocxCodec,
        &export_ctx(&imported_strict.package),
        &downgrade_opts,
    )
    .expect("downgrade strict to transitional");
    assert!(downgraded.warnings.is_empty());
    let downgraded_reimport =
        DocumentImporter::import(&DocxCodec, &downgraded.bytes, &ImportOptions::default())
            .expect("reimport downgraded");
    assert_eq!(
        downgraded_reimport.package.conformance(),
        OoxmlConformance::Transitional
    );
    assert!(
        diff_semantic_digests(
            &semantic_digest(&imported_strict.package),
            &semantic_digest(&downgraded_reimport.package)
        )
        .is_empty()
    );

    // DotxCodec also respects `Preserve` on Strict packages.
    let dotx_strict = DocumentExporter::export(
        &DotxCodec,
        &export_ctx(&imported_strict.package),
        &ExportOptions::default(),
    )
    .expect("preserve strict dotx");
    let dotx_zip = read_zip_bounded(&dotx_strict.bytes, &ResourceLimits::DEFAULT).unwrap();
    let dotx_doc = std::str::from_utf8(&dotx_zip.get("word/document.xml").unwrap().bytes).unwrap();
    assert!(dotx_doc.contains("http://purl.oclc.org/ooxml/wordprocessingml/main"));
    assert!(dotx_doc.contains(r#"w:conformance="strict""#));
}

#[test]
fn docm_roundtrip_preserves_vba_sha256_and_activex_and_emits_inactive_warning() {
    use rocx_store::{CONTENT_TYPE_DOCUMENT_MACRO_MAIN, list_activex_parts};

    let mut pkg = build_multipart_package(PackageKind::MacroDocument);
    let (vba_bytes, activex_bin, _) = attach_inert_macro_and_activex_parts(&mut pkg);
    let expected_vba_sha = sha256_hex(&vba_bytes);
    let expected_ax_sha = sha256_hex(&activex_bin);

    let exported =
        DocumentExporter::export(&DocmCodec, &export_ctx(&pkg), &ExportOptions::default())
            .expect("export docm");
    assert_eq!(exported.format, FormatId::Docm);

    let registry = FormatRegistry::with_builtin_codecs();
    assert_eq!(
        registry.detect_format(&exported.bytes, None, None),
        Some(FormatId::Docm)
    );
    assert_eq!(
        registry.detect_format(&exported.bytes, Some("docx"), None),
        Some(FormatId::Docm),
        "macro-enabled content type wins over .docx extension"
    );

    let imported = registry
        .import_with_auto_detect(
            &exported.bytes,
            Some("docm"),
            None,
            &ImportOptions::default(),
        )
        .expect("import docm");
    assert_eq!(imported.format, FormatId::Docm);
    assert!(!imported.lossy_source);
    assert_eq!(imported.package.package_kind(), PackageKind::MacroDocument);
    assert_eq!(
        imported
            .package
            .content_types()
            .resolve(imported.package.main_part_id().as_str()),
        Some(CONTENT_TYPE_DOCUMENT_MACRO_MAIN)
    );
    assert!(
        imported
            .warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("inactive")),
        "expected inactive macro warning, got: {:?}",
        imported.warnings
    );

    let vba_id = PartId::new("word/vbaProject.bin").unwrap();
    let vba_data_id = PartId::new("word/vbaData.xml").unwrap();
    let ax_bin_id = PartId::new("word/activeX/activeX1.bin").unwrap();
    let ax_xml_id = PartId::new("word/activeX/activeX1.xml").unwrap();
    assert_eq!(
        sha256_hex(
            imported
                .package
                .raw_part(&vba_id)
                .expect("vbaProject.bin preserved")
        ),
        expected_vba_sha
    );
    assert_eq!(
        sha256_hex(
            imported
                .package
                .raw_part(&ax_bin_id)
                .expect("activeX1.bin preserved")
        ),
        expected_ax_sha
    );
    assert!(imported.package.part(&vba_data_id).is_some());
    assert!(imported.package.part(&ax_xml_id).is_some());
    assert_eq!(list_activex_parts(&imported.package).len(), 2);

    // Dirty edit round-trip preserves vbaProject.bin SHA-256 and MacroDocument content type.
    let mut store = TreePackageStore::new(imported.package);
    let p0 = store.body().index().paragraphs()[0];
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Dirty edit: ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("dirty edit");
    let dirty_pkg = store.snapshot();
    let dirty_export = DocumentExporter::export(
        &DocmCodec,
        &export_ctx(&dirty_pkg),
        &ExportOptions::default(),
    )
    .expect("dirty docm export");
    let dirty_reimport =
        DocumentImporter::import(&DocmCodec, &dirty_export.bytes, &ImportOptions::default())
            .expect("dirty docm reimport");
    assert_eq!(
        dirty_reimport.package.package_kind(),
        PackageKind::MacroDocument
    );
    assert_eq!(
        sha256_hex(dirty_reimport.package.raw_part(&vba_id).unwrap()),
        expected_vba_sha
    );
}

#[test]
fn docm_export_as_docx_and_dotx_strips_vba_cleanly() {
    use rocx_store::has_vba_macros;

    let mut pkg = build_multipart_package(PackageKind::MacroDocument);
    let _ = attach_inert_macro_and_activex_parts(&mut pkg);
    let vba_id = PartId::new("word/vbaProject.bin").unwrap();
    let vba_data_id = PartId::new("word/vbaData.xml").unwrap();

    // Saving/exporting .docm as macro-free .docx/.dotx strips VBA cleanly.
    let as_docx =
        DocumentExporter::export(&DocxCodec, &export_ctx(&pkg), &ExportOptions::default())
            .expect("export docm as macro-free docx");
    let docx_reimport =
        DocumentImporter::import(&DocxCodec, &as_docx.bytes, &ImportOptions::default())
            .expect("reimport macro-free docx");
    assert_eq!(docx_reimport.package.package_kind(), PackageKind::Document);
    assert!(!has_vba_macros(&docx_reimport.package));
    assert!(docx_reimport.package.raw_part(&vba_id).is_none());
    assert!(docx_reimport.package.part(&vba_data_id).is_none());
    assert!(
        docx_reimport
            .package
            .content_types()
            .resolve("word/vbaProject.bin")
            .is_none()
    );
    assert!(
        !docx_reimport
            .package
            .content_types()
            .resolved_overrides()
            .contains_key("word/vbadata.xml")
    );
    assert_ne!(
        docx_reimport
            .package
            .content_types()
            .resolve("word/vbaData.xml"),
        Some(rocx_store::CONTENT_TYPE_VBA_DATA)
    );
    assert!(docx_reimport.warnings.is_empty());

    let as_dotx =
        DocumentExporter::export(&DotxCodec, &export_ctx(&pkg), &ExportOptions::default())
            .expect("export docm as macro-free dotx");
    let dotx_reimport = DocumentImporter::import(
        &DotxCodec,
        &as_dotx.bytes,
        &ImportOptions {
            template_open_mode: TemplateOpenMode::EditTemplate,
            ..ImportOptions::default()
        },
    )
    .expect("reimport macro-free dotx");
    assert_eq!(dotx_reimport.package.package_kind(), PackageKind::Template);
    assert!(!has_vba_macros(&dotx_reimport.package));
}
