use super::*;

#[test]
fn dotm_codec_supports_edit_and_new_doc_modes_and_macro_stripping() {
    use rocx_store::{CONTENT_TYPE_TEMPLATE_MACRO_MAIN, has_vba_macros};

    let mut pkg = build_multipart_package(PackageKind::MacroTemplate);
    let (vba_bytes, _, _) = attach_inert_macro_and_activex_parts(&mut pkg);
    let expected_vba_sha = sha256_hex(&vba_bytes);

    let exported =
        DocumentExporter::export(&DotmCodec, &export_ctx(&pkg), &ExportOptions::default())
            .expect("export dotm");
    assert_eq!(exported.format, FormatId::Dotm);

    let registry = FormatRegistry::with_builtin_codecs();
    assert_eq!(
        registry.detect_format(&exported.bytes, None, None),
        Some(FormatId::Dotm)
    );
    assert_eq!(
        registry.capabilities(&FormatId::Docm),
        CodecCapabilities {
            can_import: true,
            can_export: true,
            lossy_import: false,
            lossy_export: false,
        }
    );
    assert_eq!(
        registry.capabilities(&FormatId::Dotm),
        CodecCapabilities {
            can_import: true,
            can_export: true,
            lossy_import: false,
            lossy_export: false,
        }
    );

    let edit_dotm = DocumentImporter::import(
        &DotmCodec,
        &exported.bytes,
        &ImportOptions {
            template_open_mode: TemplateOpenMode::EditTemplate,
            ..ImportOptions::default()
        },
    )
    .expect("open dotm for editing");
    assert_eq!(edit_dotm.format, FormatId::Dotm);
    assert_eq!(edit_dotm.package.package_kind(), PackageKind::MacroTemplate);
    assert_eq!(
        edit_dotm
            .package
            .content_types()
            .resolve(edit_dotm.package.main_part_id().as_str()),
        Some(CONTENT_TYPE_TEMPLATE_MACRO_MAIN)
    );
    let vba_id = PartId::new("word/vbaProject.bin").unwrap();
    assert_eq!(
        sha256_hex(edit_dotm.package.raw_part(&vba_id).unwrap()),
        expected_vba_sha
    );
    assert!(
        edit_dotm
            .warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("inactive"))
    );

    let source_path = if cfg!(windows) {
        Path::new(r"C:\Templates\MacroCorp.dotm").to_path_buf()
    } else {
        Path::new("/tmp/Templates/MacroCorp.dotm").to_path_buf()
    };
    let new_doc = DocumentImporter::import(
        &DotmCodec,
        &exported.bytes,
        &ImportOptions {
            template_open_mode: TemplateOpenMode::OpenAsNewDocument,
            source_path: Some(source_path),
            is_global_normal: false,
            ..ImportOptions::default()
        },
    )
    .expect("new doc from dotm");
    assert_eq!(new_doc.package.package_kind(), PackageKind::Document);
    assert!(!has_vba_macros(&new_doc.package));
    assert!(has_attached_template_element(&new_doc.package));
    assert!(
        new_doc
            .warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("inactive"))
    );

    // Respects max_warnings = 0.
    let silent = DocumentImporter::import(
        &DotmCodec,
        &exported.bytes,
        &ImportOptions {
            limits: ResourceLimits {
                max_warnings: 0,
                ..ResourceLimits::DEFAULT
            },
            template_open_mode: TemplateOpenMode::EditTemplate,
            ..ImportOptions::default()
        },
    )
    .expect("dotm import with max_warnings=0");
    assert!(silent.warnings.is_empty());
}

#[test]
fn mock_pro_crypto_provider_roundtrips_encrypted_ooxml_and_community_fails_closed() {
    use std::sync::Arc;

    use rocx_contracts::{OoxmlCryptoProvider, SecretCredential, SecurityProviders};
    use rocx_store::{
        CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN, CONTENT_TYPE_DIGITAL_SIGNATURE_XML,
        REL_TYPE_DIGITAL_SIGNATURE, REL_TYPE_DIGITAL_SIGNATURE_ORIGIN, TargetMode,
        add_relationship, ensure_part,
    };

    struct MockXorOle2Crypto;
    const MOCK_HEADER: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, b'M', b'K'];

    impl OoxmlCryptoProvider for MockXorOle2Crypto {
        fn is_encrypted_container(&self, bytes: &[u8]) -> bool {
            bytes.starts_with(MOCK_HEADER)
        }

        fn decrypt_package(
            &self,
            bytes: &[u8],
            credential: &SecretCredential,
            _limits: &ResourceLimits,
        ) -> Result<Vec<u8>, EngineError> {
            let payload = bytes
                .strip_prefix(MOCK_HEADER)
                .ok_or(EngineError::EncryptedDocumentUnsupported)?;
            if credential.as_str() != "pro-secret" {
                return Err(EngineError::SecurityViolation("wrong password".to_owned()));
            }
            Ok(payload.iter().map(|b| b ^ 0x5A).collect())
        }

        fn encrypt_package(
            &self,
            package_bytes: &[u8],
            credential: &SecretCredential,
            _limits: &ResourceLimits,
        ) -> Result<Vec<u8>, EngineError> {
            if credential.is_empty() {
                return Err(EngineError::SecurityViolation(
                    "password must not be empty".to_owned(),
                ));
            }
            let mut out = MOCK_HEADER.to_vec();
            out.extend(package_bytes.iter().map(|b| b ^ 0x5A));
            Ok(out)
        }
    }

    let pkg = build_multipart_package(PackageKind::Document);
    let ctx = export_ctx(&pkg);
    let cred = SecretCredential::new("pro-secret");

    // Community registry fails closed on encrypted export.
    let community_registry = FormatRegistry::with_builtin_codecs();
    let community_export_err = community_registry
        .export_bytes(
            &FormatId::Docx,
            &ctx,
            &ExportOptions {
                password: Some(cred.clone()),
                ..ExportOptions::default()
            },
        )
        .expect_err("community must reject password-protected export");
    assert!(community_export_err.is_encrypted_document());

    // Pro registry encrypts on export and decrypts on import.
    let pro_registry = FormatRegistry::with_builtin_codecs().with_security_providers(
        SecurityProviders::community().with_crypto(Arc::new(MockXorOle2Crypto)),
    );
    let encrypted = pro_registry
        .export_bytes(
            &FormatId::Docx,
            &ctx,
            &ExportOptions {
                password: Some(cred.clone()),
                ..ExportOptions::default()
            },
        )
        .expect("pro encrypted export");
    assert!(encrypted.bytes.starts_with(MOCK_HEADER));

    // Community fails closed on the Pro-encrypted container.
    let community_import_err = community_registry
        .import_with_auto_detect(
            &encrypted.bytes,
            Some("docx"),
            None,
            &ImportOptions {
                password: Some(cred.clone()),
                ..ImportOptions::default()
            },
        )
        .expect_err("community must reject encrypted container");
    assert!(community_import_err.is_encrypted_document());

    // Pro without password fails with SecurityViolation; wrong password fails cleanly.
    assert!(matches!(
        pro_registry.import_bytes(&FormatId::Docx, &encrypted.bytes, &ImportOptions::default()),
        Err(IoError::Engine(EngineError::SecurityViolation(_)))
    ));
    assert!(matches!(
        pro_registry.import_bytes(
            &FormatId::Docx,
            &encrypted.bytes,
            &ImportOptions {
                password: Some(SecretCredential::new("wrong")),
                ..ImportOptions::default()
            }
        ),
        Err(IoError::Engine(EngineError::SecurityViolation(_)))
    ));

    // Pro with right password round-trips seamlessly.
    let decrypted = pro_registry
        .import_with_auto_detect(
            &encrypted.bytes,
            Some("docx"),
            None,
            &ImportOptions {
                password: Some(cred),
                ..ImportOptions::default()
            },
        )
        .expect("pro encrypted import");
    assert!(
        diff_semantic_digests(&semantic_digest(&pkg), &semantic_digest(&decrypted.package))
            .is_empty()
    );

    // Signature stripping option cleans `_xmlsignatures/*` during export.
    let mut signed = OoxmlPackage::new_blank();
    let origin_id = PartId::new("_xmlsignatures/origin.sigs").unwrap();
    let sig_id = PartId::new("_xmlsignatures/sig1.xml").unwrap();
    ensure_raw_part(
        &mut signed,
        origin_id.clone(),
        CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN,
        Vec::new(),
    )
    .unwrap();
    let raw_xml = rocx_store::read_xml_bounded(
            br#"<?xml version="1.0" encoding="UTF-8"?><Signature xmlns="http://www.w3.org/2000/09/xmldsig#"/>"#,
            &ResourceLimits::DEFAULT,
        )
        .unwrap();
    let mut wc = rocx_store::WarningCollector::new(8);
    let sig_part = rocx_store::build_ooxml_part(
        sig_id,
        CONTENT_TYPE_DIGITAL_SIGNATURE_XML,
        &raw_xml,
        &mut wc,
    )
    .unwrap();
    ensure_part(&mut signed, sig_part).unwrap();
    let _ = add_relationship(
        &mut signed,
        None,
        REL_TYPE_DIGITAL_SIGNATURE_ORIGIN,
        "_xmlsignatures/origin.sigs",
        TargetMode::Internal,
    )
    .unwrap();
    let _ = add_relationship(
        &mut signed,
        Some(&origin_id),
        REL_TYPE_DIGITAL_SIGNATURE,
        "sig1.xml",
        TargetMode::Internal,
    )
    .unwrap();
    assert!(signed.has_digital_signatures());

    let stripped_export = community_registry
        .export_bytes(
            &FormatId::Docx,
            &export_ctx(&signed),
            &ExportOptions {
                strip_digital_signatures: true,
                ..ExportOptions::default()
            },
        )
        .expect("export stripping digital signatures");
    let reopened = community_registry
        .import_bytes(
            &FormatId::Docx,
            &stripped_export.bytes,
            &ImportOptions::default(),
        )
        .expect("reimport stripped package");
    assert!(!reopened.package.has_digital_signatures());
    assert!(signed.has_digital_signatures());
}

#[test]
fn export_with_embed_fonts_and_recompute_app_props_round_trips_and_defaults_keep_off() {
    let mut pkg = OoxmlPackage::new_blank();
    let doc_part = pkg.main_part_id().clone();
    let para_id = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("p"))
        .unwrap()
        .id;
    let mut store = rocx_store::TreeDocumentStore::new(pkg);
    store
        .transact([TreeDocOp::InsertText {
            paragraph_id: para_id,
            offset: 0,
            text: "Subsetted Calibri text 123".to_owned(),
        }])
        .expect("insert text");
    pkg = store.snapshot();

    let font_table_id = PartId::new("word/fontTable.xml").unwrap();
    let app_props_id = PartId::new("docProps/app.xml").unwrap();

    // Default export must not embed fonts or fabricate app.xml when disabled.
    let default_art = DocxCodec
        .export(&export_ctx(&pkg), &ExportOptions::default())
        .expect("default export");
    let default_reopened = DocxCodec
        .import(&default_art.bytes, &ImportOptions::default())
        .expect("default import");
    assert!(default_reopened.package.part(&font_table_id).is_none());
    assert!(default_reopened.package.part(&app_props_id).is_none());

    // Export with embed_fonts + recompute_app_properties enabled.
    let art = DocxCodec
        .export(
            &export_ctx(&pkg),
            &ExportOptions {
                embed_fonts: true,
                recompute_app_properties: true,
                ..ExportOptions::default()
            },
        )
        .expect("export with embed_fonts + recompute_app_properties");
    let reopened = DocxCodec
        .import(&art.bytes, &ImportOptions::default())
        .expect("reimport embedded package");

    let app_part = reopened
        .package
        .part(&app_props_id)
        .expect("app.xml created");
    let app_xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(app_part).expect("serialize app"))
            .unwrap();
    assert!(app_xml.contains("<Application>Rocx</Application>"));
    assert!(!app_xml.contains("MIT"));

    let font_table = reopened
        .package
        .part(&font_table_id)
        .expect("fontTable.xml written");
    let ft_xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(font_table).expect("serialize fontTable"),
    )
    .unwrap();
    assert!(ft_xml.contains("embedRegular"));
    assert!(ft_xml.contains("fontKey="));

    // Extract fontKey from <w:embedRegular w:fontKey="{...}"/> and verify ODTTF deobfuscation.
    let embed_el = font_table
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("font"))
        .flat_map(|f| f.children.iter().filter_map(OoxmlNode::as_element))
        .find(|e| e.is_wml("embedRegular"))
        .expect("embedRegular element");
    let font_key = embed_el
        .attr(&rocx_store::XmlNamespace::Wml, "fontKey")
        .expect("fontKey attr");
    let rel_id = embed_el
        .attr(&rocx_store::XmlNamespace::Rels, "id")
        .expect("r:id attr");
    let font_rel = reopened
        .package
        .relationships()
        .for_owner(Some(&font_table_id))
        .iter()
        .find(|r| r.id == rel_id)
        .expect("font relationship");
    let font_part_id = font_rel
        .resolved_target
        .clone()
        .unwrap_or_else(|| PartId::new(format!("word/{}", font_rel.raw_target)).unwrap());
    let raw_odttf = reopened
        .package
        .raw_part(&font_part_id)
        .expect("odttf raw part present");
    let restored = rocx_fonts::deobfuscate_odttf(font_key, raw_odttf)
        .expect("embedded odttf deobfuscates to valid SFNT");
    assert!(reopened.package.part(&doc_part).is_some());
    assert!(restored.len() > 100);

    // Exceeding max_package_bytes during font embedding must reject cleanly upfront.
    let mut tight_limits = ResourceLimits::DEFAULT;
    tight_limits.max_package_bytes = 512;
    let err = DocxCodec
        .export(
            &export_ctx(&pkg),
            &ExportOptions {
                limits: tight_limits,
                embed_fonts: true,
                ..ExportOptions::default()
            },
        )
        .expect_err("tiny max_package_bytes rejects embedded font");
    assert!(matches!(err, IoError::LimitExceeded(_)));
}
