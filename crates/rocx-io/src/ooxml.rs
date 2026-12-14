//! Lossless `.docx` and `.dotx` OOXML codecs and Word template open semantics.

use rocx_contracts::{
    EngineError, FidelityDiagnosticKind, FidelityDiagnostics, ImportWarning, ImportWarningKind,
};
use rocx_store::{
    OoxmlConformance, OoxmlPackage, PackageKind, convert_to_template, is_ole2_compound_binary,
    new_document_from_template, open_template_for_editing, set_main_document_content_type,
};

use crate::{
    DocumentExporter, DocumentImporter, ExportArtifact, ExportContext, ExportOptions, FormatId,
    ImportOptions, ImportResult, IoError, OoxmlExportConformance, TemplateOpenMode,
};

/// Lossless WordprocessingML document codec (`.docx`).
#[derive(Debug, Clone, Copy, Default)]
pub struct DocxCodec;

/// Lossless WordprocessingML template codec (`.dotx`).
#[derive(Debug, Clone, Copy, Default)]
pub struct DotxCodec;

fn preflight_ooxml_import(bytes: &[u8], opts: &ImportOptions) -> Result<(), IoError> {
    opts.cancel.check()?;

    if bytes.len() > opts.limits.max_package_bytes {
        return Err(IoError::LimitExceeded(format!(
            "package input size {} bytes exceeds max_package_bytes {}",
            bytes.len(),
            opts.limits.max_package_bytes
        )));
    }

    if is_ole2_compound_binary(bytes) {
        return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
    }

    Ok(())
}

fn resolve_export_conformance(
    package: &OoxmlPackage,
    selector: OoxmlExportConformance,
) -> OoxmlConformance {
    match selector {
        OoxmlExportConformance::Preserve => package.conformance(),
        OoxmlExportConformance::Transitional => OoxmlConformance::Transitional,
        OoxmlExportConformance::Strict => OoxmlConformance::Strict,
    }
}

fn finalize_ooxml_export(
    bytes: Vec<u8>,
    warnings: Vec<ImportWarning>,
    format: FormatId,
    opts: &ExportOptions,
) -> Result<ExportArtifact, IoError> {
    opts.cancel.check()?;

    if bytes.len() > opts.limits.max_package_bytes {
        return Err(IoError::LimitExceeded(format!(
            "exported package size {} bytes exceeds max_package_bytes {}",
            bytes.len(),
            opts.limits.max_package_bytes
        )));
    }

    let mut diagnostics = FidelityDiagnostics::new();
    for warning in &warnings {
        if warning.kind == ImportWarningKind::Loss {
            let code = if warning.message.contains("ISO 8601") {
                "strict_invalid_datetime"
            } else {
                "strict_legacy_attribute_dropped"
            };
            diagnostics.record(FidelityDiagnosticKind::UnsupportedXmlElement, code);
        }
    }

    Ok(ExportArtifact {
        bytes,
        format,
        warnings,
        diagnostics,
        sidecar_media: Vec::new(),
    })
}

impl DocumentImporter for DocxCodec {
    fn format(&self) -> FormatId {
        FormatId::Docx
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        preflight_ooxml_import(bytes, opts)?;
        let (mut package, mut warnings) = OoxmlPackage::from_bytes(bytes, &opts.limits)?;
        opts.cancel.check()?;

        if package.package_kind() == PackageKind::Template {
            // Word and LibreOffice open `.docx` files whose `[Content_Types].xml` declares
            // `template.main+xml` as regular documents; normalize to Document so save stays valid.
            set_main_document_content_type(&mut package, PackageKind::Document)?;
            if warnings.len() < opts.limits.max_warnings {
                warnings.push(ImportWarning {
                    kind: ImportWarningKind::Repair,
                    part: Some(package.main_part_id().as_str().to_owned()),
                    message: "normalized template main content type to Word document (.docx)"
                        .to_owned(),
                });
            }
        } else if package.package_kind() != PackageKind::Document {
            return Err(IoError::InvalidInput(format!(
                "expected Word document (.docx) package, found {:?}",
                package.package_kind()
            )));
        }

        Ok(ImportResult {
            package,
            format: FormatId::Docx,
            warnings,
            lossy_source: false,
        })
    }
}

impl DocumentExporter for DocxCodec {
    fn format(&self) -> FormatId {
        FormatId::Docx
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        opts.cancel.check()?;

        let target_conformance = resolve_export_conformance(ctx.package, opts.ooxml_conformance);
        let (bytes, warnings) = if ctx.package.package_kind() == PackageKind::Document {
            ctx.package
                .to_bytes_with_conformance(target_conformance, opts.limits.max_warnings)?
        } else {
            let mut cloned = ctx.package.clone();
            set_main_document_content_type(&mut cloned, PackageKind::Document)?;
            cloned.to_bytes_with_conformance(target_conformance, opts.limits.max_warnings)?
        };

        finalize_ooxml_export(bytes, warnings, FormatId::Docx, opts)
    }
}

impl DocumentImporter for DotxCodec {
    fn format(&self) -> FormatId {
        FormatId::Dotx
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        preflight_ooxml_import(bytes, opts)?;
        let (template, warnings) = open_template_for_editing(bytes, &opts.limits)?;
        opts.cancel.check()?;

        let package = match opts.template_open_mode {
            TemplateOpenMode::OpenAsNewDocument => new_document_from_template(
                &template,
                opts.source_path.as_deref(),
                opts.is_global_normal,
            )?,
            TemplateOpenMode::EditTemplate => template,
        };

        Ok(ImportResult {
            package,
            format: FormatId::Dotx,
            warnings,
            lossy_source: false,
        })
    }
}

impl DocumentExporter for DotxCodec {
    fn format(&self) -> FormatId {
        FormatId::Dotx
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        opts.cancel.check()?;
        let target_conformance = resolve_export_conformance(ctx.package, opts.ooxml_conformance);
        let template = convert_to_template(ctx.package)?;
        let (bytes, warnings) =
            template.to_bytes_with_conformance(target_conformance, opts.limits.max_warnings)?;
        finalize_ooxml_export(bytes, warnings, FormatId::Dotx, opts)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rocx_contracts::{EngineError, ImportWarningKind, PartId, ResourceLimits};
    use rocx_store::{
        HeaderFooterKind, HeaderFooterType, LifecycleOp, NoteKind, OoxmlNode, OoxmlPackage,
        OoxmlProperty, PackageKind, REL_TYPE_ATTACHED_TEMPLATE, StoryScope, StyleDefinition,
        StyleKind, StyleOp, TransactionOptions, TreeDocOp, TreePackageStore,
        canonical_ooxml_fingerprint, diff_semantic_digests, ensure_raw_part,
        inspect_attached_template, semantic_digest, settings_part_id,
    };

    use super::{DocxCodec, DotxCodec};
    use crate::{
        CancellationToken, CodecCapabilities, DocumentExporter, DocumentImporter, ExportContext,
        ExportOptions, FormatId, FormatRegistry, ImportOptions, IoError, OoxmlExportConformance,
        TemplateOpenMode,
    };

    const TINY_PNG_BYTES: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    const OLE2_HEADER: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00, 0x00];

    fn export_ctx(package: &OoxmlPackage) -> ExportContext<'_> {
        ExportContext {
            package,
            layout: None,
            fonts: None,
        }
    }

    fn build_multipart_package(kind: PackageKind) -> OoxmlPackage {
        let base = match kind {
            PackageKind::Document => OoxmlPackage::new_blank(),
            PackageKind::Template => OoxmlPackage::new_blank_template(),
        };
        let mut store = TreePackageStore::new(base);
        let p0 = store.body().index().paragraphs()[0];

        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Multi-part body paragraph".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert body text");

        let mut custom_style = StyleDefinition::new(StyleKind::Paragraph, "Callout", "Callout");
        custom_style.based_on = Some("Normal".to_owned());
        custom_style.r_pr = vec![
            OoxmlProperty::flag("b"),
            OoxmlProperty::val("color", "1F4E79"),
        ];
        store
            .apply_style_op(StyleOp::CreateStyle(custom_style))
            .expect("create style");

        let hf_change = store
            .apply_lifecycle_op(
                &LifecycleOp::CreateHeaderFooter {
                    section_index: 0,
                    kind: HeaderFooterKind::Header,
                    hf_type: HeaderFooterType::Default,
                },
                TransactionOptions::interactive(),
            )
            .expect("create header");
        let header_scope = hf_change.story.expect("header scope");
        let header_p0 = store
            .story_store(header_scope.clone())
            .expect("open header story")
            .index()
            .paragraphs()[0];
        store
            .transact_story(
                header_scope,
                [TreeDocOp::InsertText {
                    paragraph_id: header_p0,
                    offset: 0,
                    text: "Header Banner".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .expect("edit header text");

        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertNote {
                    note_kind: NoteKind::Footnote,
                    paragraph_id: p0,
                    offset: 5,
                    text: "Footnote detail".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .expect("insert footnote");

        let mut pkg = store.snapshot();
        let media_id = PartId::new("word/media/tiny.png").expect("valid media part id");
        ensure_raw_part(&mut pkg, media_id, "image/png", TINY_PNG_BYTES.to_vec())
            .expect("attach raw png part");
        pkg
    }

    fn has_attached_template_element(pkg: &OoxmlPackage) -> bool {
        let Some(settings_id) = settings_part_id(pkg) else {
            return false;
        };
        let Some(settings_part) = pkg.part(&settings_id) else {
            return false;
        };
        settings_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|elem| elem.is_wml("attachedTemplate"))
    }

    #[test]
    fn docx_codec_roundtrips_d9_fingerprint_and_semantic_digest() {
        let pkg = build_multipart_package(PackageKind::Document);
        let ctx = export_ctx(&pkg);
        let artifact = DocumentExporter::export(&DocxCodec, &ctx, &ExportOptions::default())
            .expect("export docx");
        assert_eq!(artifact.format, FormatId::Docx);
        assert!(artifact.warnings.is_empty());
        assert!(artifact.sidecar_media.is_empty());

        let imported =
            DocumentImporter::import(&DocxCodec, &artifact.bytes, &ImportOptions::default())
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
        let artifact = DocumentExporter::export(&DotxCodec, &ctx, &ExportOptions::default())
            .expect("export dotx");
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
        let from_normal =
            DocumentImporter::import(&DotxCodec, &artifact.bytes, &global_normal_opts)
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

        let docx_err = DocumentImporter::import(&DocxCodec, OLE2_HEADER, &opts)
            .expect_err("OLE2 docx must fail");
        assert!(docx_err.is_encrypted_document());
        assert_eq!(
            docx_err,
            IoError::Engine(EngineError::EncryptedDocumentUnsupported)
        );

        let dotx_err = DocumentImporter::import(&DotxCodec, OLE2_HEADER, &opts)
            .expect_err("OLE2 dotx must fail");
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
        let docx_from_tpl =
            DocumentImporter::import(&DocxCodec, &tpl_bytes, &ImportOptions::default())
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

        let reopened =
            DocumentImporter::import(&DocxCodec, &exported.bytes, &ImportOptions::default())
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

    fn build_legacy_transitional_fixture() -> Vec<u8> {
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
        };

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let trans_root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let trans_doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let trans_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:tbl>
                        <w:tblPr><w:tblLook w:val="04A0"/></w:tblPr>
                        <w:tr><w:tc><w:p>
                            <w:ins w:id="1" w:author="Editor" w:date="2026-06-01 12:30:00">
                                <w:r><w:t>Hello Strict</w:t></w:r>
                            </w:ins>
                        </w:p></w:tc></w:tr>
                    </w:tbl>
                </w:body>
            </w:document>"#
        );
        let trans_styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let trans_settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:writeProtection w:edit="readOnly" w:enforcement="1" w:cryptAlgorithmClass="hash" w:hash="abcd=="/></w:settings>"#
        );
        write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), trans_root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                trans_doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), trans_doc.as_bytes()),
            ("word/styles.xml".to_owned(), trans_styles.as_bytes()),
            ("word/settings.xml".to_owned(), trans_settings.as_bytes()),
        ])
        .unwrap()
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
        let preserved_zip =
            read_zip_bounded(&preserved_trans.bytes, &ResourceLimits::DEFAULT).unwrap();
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

        let strict_zip =
            read_zip_bounded(&exported_strict.bytes, &ResourceLimits::DEFAULT).unwrap();
        let strict_rels =
            std::str::from_utf8(&strict_zip.get("_rels/.rels").unwrap().bytes).unwrap();
        assert!(strict_rels.contains(
            "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument"
        ));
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
        let clean_strict =
            DocumentExporter::export(&DocxCodec, &export_ctx(&clean_pkg), &strict_opts)
                .expect("clean strict export");
        assert!(clean_strict.warnings.is_empty());
        assert!(clean_strict.diagnostics.is_empty());

        let imported_strict =
            DocumentImporter::import(&DocxCodec, &clean_strict.bytes, &ImportOptions::default())
                .expect("reimport clean strict");
        assert_eq!(imported_strict.package.conformance(), OoxmlConformance::Strict);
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
        let dotx_doc =
            std::str::from_utf8(&dotx_zip.get("word/document.xml").unwrap().bytes).unwrap();
        assert!(dotx_doc.contains("http://purl.oclc.org/ooxml/wordprocessingml/main"));
        assert!(dotx_doc.contains(r#"w:conformance="strict""#));
    }
}
