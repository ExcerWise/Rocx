use super::*;

#[test]
fn docm_and_dotm_session_lifecycle_preserves_inert_vba_and_strips_on_save_as_docx() {
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_contracts::{ImportWarningKind, PartId};
    use rocx_store::{
        CONTENT_TYPE_VBA_PROJECT, PackageKind, REL_TYPE_VBA_PROJECT, TargetMode, add_relationship,
        ensure_raw_part, has_vba_macros,
    };

    use crate::PathSandbox;

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "rocx_docm_session_{}_{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();

    let mut docm_pkg = OoxmlPackage::new_blank_macro_document();
    let main_id = docm_pkg.main_part_id().clone();
    let vba_id = PartId::new("word/vbaProject.bin").unwrap();
    let vba_bytes = b"\xD0\xCF\x11\xE0SESSION_VBA".to_vec();
    ensure_raw_part(
        &mut docm_pkg,
        vba_id.clone(),
        CONTENT_TYPE_VBA_PROJECT,
        vba_bytes.clone(),
    )
    .unwrap();
    let _ = add_relationship(
        &mut docm_pkg,
        Some(&main_id),
        REL_TYPE_VBA_PROJECT,
        "vbaProject.bin",
        TargetMode::Internal,
    )
    .unwrap();

    let docm_path = dir.join("macro_doc.docm");
    let docm_bytes = docm_pkg.to_bytes().unwrap();
    std::fs::write(&docm_path, &docm_bytes).unwrap();

    let registry = FormatRegistry::with_builtin_codecs();
    let cfg = SessionConfig {
        sandbox: PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]),
        ..SessionConfig::default()
    };
    let docm_import = registry
        .import_with_auto_detect(&docm_bytes, Some("docm"), None, &ImportOptions::default())
        .unwrap();
    let warnings = docm_import.warnings.clone();
    let mut session =
        EditorSession::from_import_result(docm_import, Some(docm_path.clone()), cfg.clone())
            .unwrap();
    assert_eq!(session.lifecycle().opened_format, FormatId::Docm);
    assert_eq!(session.package().package_kind(), PackageKind::MacroDocument);
    assert!(!session.requires_save_as());
    assert_eq!(
        session.package().raw_part(&vba_id),
        Some(vba_bytes.as_slice())
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("inactive"))
    );

    let p0 = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Edited ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert!(session.store().can_undo());

    let saved_docm = session.save_to_bytes(FormatId::Docm).unwrap();
    let (reopened_docm, _) =
        OoxmlPackage::from_bytes(&saved_docm, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(reopened_docm.package_kind(), PackageKind::MacroDocument);
    assert_eq!(reopened_docm.raw_part(&vba_id), Some(vba_bytes.as_slice()));

    let docx_path = dir.join("clean.docx");
    let save_as_docx = session
        .save_to_path_with_format_detailed(&docx_path, FormatId::Docx, true)
        .unwrap();
    assert_eq!(
        save_as_docx.stripped_categories,
        vec!["embeddedObjectsAndMacros".to_owned()]
    );
    // In-memory session and undo history must also reflect the macro-free .docx target.
    assert_eq!(session.lifecycle().opened_format, FormatId::Docx);
    assert_eq!(session.package().package_kind(), PackageKind::Document);
    assert!(!has_vba_macros(session.package()));
    assert!(
        super::super::inspect_save_loss_categories(&FormatId::Docx, session.package()).is_empty()
    );
    assert!(session.store().can_undo());
    session.undo().expect("undo preserved across OOXML Save As");
    assert_eq!(session.package().package_kind(), PackageKind::Document);
    assert!(!has_vba_macros(session.package()));
    let saved_docx_bytes = std::fs::read(&docx_path).unwrap();
    let (reopened_docx, _) =
        OoxmlPackage::from_bytes(&saved_docx_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(reopened_docx.package_kind(), PackageKind::Document);
    assert!(!has_vba_macros(&reopened_docx));

    check_macro_template_session(&dir, &registry, cfg, vba_id, vba_bytes);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_security_providers_and_signature_invalidation_warning_and_stripping_work() {
    use std::sync::Arc;

    use rocx_contracts::{
        EngineError, OoxmlCryptoProvider, PartId, ProtectionPasswordTuple,
        ProtectionPasswordVerifier, SecretCredential, SecurityProviders,
    };

    use crate::{CommandError, PathSandbox};
    use rocx_store::{
        CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN, CONTENT_TYPE_DIGITAL_SIGNATURE_XML,
        REL_TYPE_DIGITAL_SIGNATURE, REL_TYPE_DIGITAL_SIGNATURE_ORIGIN, TargetMode,
        add_relationship, ensure_part, ensure_raw_part,
    };

    struct MockSessionCrypto;
    const HDR: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, b'S', b'S'];
    impl OoxmlCryptoProvider for MockSessionCrypto {
        fn is_encrypted_container(&self, bytes: &[u8]) -> bool {
            bytes.starts_with(HDR)
        }

        fn decrypt_package(
            &self,
            bytes: &[u8],
            credential: &SecretCredential,
            _limits: &ResourceLimits,
        ) -> Result<Vec<u8>, EngineError> {
            let body = bytes
                .strip_prefix(HDR)
                .ok_or(EngineError::EncryptedDocumentUnsupported)?;
            if credential.as_str() != "sess-pw" {
                return Err(EngineError::SecurityViolation("bad password".to_owned()));
            }
            Ok(body.iter().map(|b| b ^ 0x33).collect())
        }

        fn encrypt_package(
            &self,
            package_bytes: &[u8],
            _credential: &SecretCredential,
            _limits: &ResourceLimits,
        ) -> Result<Vec<u8>, EngineError> {
            let mut out = HDR.to_vec();
            out.extend(package_bytes.iter().map(|b| b ^ 0x33));
            Ok(out)
        }
    }

    struct MockSessionVerifier;
    impl ProtectionPasswordVerifier for MockSessionVerifier {
        fn verify_password(
            &self,
            _tuple: &ProtectionPasswordTuple,
            credential: &SecretCredential,
        ) -> Result<bool, EngineError> {
            Ok(credential.as_str() == "prot-ok")
        }

        fn generate_password(
            &self,
            _credential: &SecretCredential,
        ) -> Result<ProtectionPasswordTuple, EngineError> {
            Ok(ProtectionPasswordTuple::default())
        }
    }

    let dir = std::env::temp_dir().join(format!(
        "rocx-session-sec-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();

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

    let mut session = EditorSession::from_package(
        signed,
        None,
        SessionConfig {
            sandbox: PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]),
            ..SessionConfig::default()
        },
    )
    .unwrap();
    assert!(session.has_digital_signatures());
    assert_eq!(session.list_digital_signature_parts().len(), 3);
    assert!(!session.will_save_invalidate_signatures());
    assert!(session.signature_invalidation_warning().is_none());
    assert!(session.last_signature_warning().is_none());

    // Edit the signed document -> warns before saving.
    let p0 = session.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Modified".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert!(session.will_save_invalidate_signatures());
    assert!(
        session
            .signature_invalidation_warning()
            .is_some_and(|w| w.contains("invalidate existing digital signatures"))
    );

    // Save without stripping -> emits last_signature_warning.
    let _saved_bytes = session.save_to_bytes(FormatId::Docx).unwrap();
    assert!(
        session
            .last_signature_warning()
            .is_some_and(|w| w.contains("invalid"))
    );

    // Make dirty again and Save As stripping signatures -> clean output without signatures or warning.
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Again ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let stripped_path = dir.join("stripped.docx");
    let written = session
        .save_to_path_stripping_signatures(&stripped_path)
        .unwrap();
    assert!(session.last_signature_warning().is_none());
    assert!(!session.has_digital_signatures());
    assert!(session.list_digital_signature_parts().is_empty());
    assert!(!session.will_save_invalidate_signatures());
    let written_bytes = std::fs::read(&written).unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&written_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(!reopened.has_digital_signatures());

    // Subsequent edit + regular save on the stripped bound file stays unsigned with no false warning.
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Clean ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert!(!session.will_save_invalidate_signatures());
    let resaved = session.save_to_path(&stripped_path).unwrap();
    assert!(session.last_signature_warning().is_none());
    let resaved_bytes = std::fs::read(&resaved).unwrap();
    let (reopened_clean, _) =
        OoxmlPackage::from_bytes(&resaved_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(!reopened_clean.has_digital_signatures());

    // Pro provider wiring on EditorSession (encrypted open + protection verifier).
    let pro_providers = SecurityProviders::community()
        .with_crypto(Arc::new(MockSessionCrypto))
        .with_password_verifier(Arc::new(MockSessionVerifier));
    session.set_security_providers(pro_providers);
    let enc_payload = MockSessionCrypto
        .encrypt_package(
            &OoxmlPackage::new_blank().to_bytes().unwrap(),
            &SecretCredential::new("sess-pw"),
            &ResourceLimits::DEFAULT,
        )
        .unwrap();
    // Missing password fails closed before invoking sandbox worker.
    let missing_pw_err = session
        .open_bytes_with_password(&enc_payload, Some("enc.docx"), Some("docx"), None)
        .expect_err("missing password must fail");
    assert!(matches!(
        missing_pw_err,
        CommandError::Engine(EngineError::SecurityViolation(_))
    ));

    // Verify document protection password delegation through EditorSession.
    let mut prot_pkg = OoxmlPackage::new_blank();
    let settings_str = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><w:settings xmlns:w="{}"><w:documentProtection w:edit="readOnly" w:enforcement="1" w:hashValue="aGFzaA==" w:saltValue="c2FsdA=="/></w:settings>"#,
        rocx_store::WML_NS
    );
    let settings_xml =
        rocx_store::read_xml_bounded(settings_str.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let mut s_wc = rocx_store::WarningCollector::new(8);
    let settings_part = rocx_store::build_ooxml_part(
        PartId::new("word/settings.xml").unwrap(),
        rocx_store::CONTENT_TYPE_SETTINGS,
        &settings_xml,
        &mut s_wc,
    )
    .unwrap();
    rocx_store::ensure_part(&mut prot_pkg, settings_part).unwrap();
    let mut prot_session = EditorSession::from_package(
        prot_pkg,
        None,
        SessionConfig {
            security_providers: Some(
                SecurityProviders::community()
                    .with_password_verifier(Arc::new(MockSessionVerifier)),
            ),
            ..SessionConfig::default()
        },
    )
    .unwrap();
    assert!(
        prot_session
            .verify_protection_password(&SecretCredential::new("prot-ok"))
            .unwrap()
    );
    assert!(
        !prot_session
            .verify_protection_password(&SecretCredential::new("wrong"))
            .unwrap()
    );
    prot_session.set_security_providers(SecurityProviders::community());
    assert!(
        !prot_session
            .verify_protection_password(&SecretCredential::new("prot-ok"))
            .unwrap()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_signature_line_sdt_command_delegates_to_signature_provider() {
    use std::sync::Arc;

    use rocx_contracts::{
        CommandId, EngineError, OoxmlSignatureProvider, OoxmlSignatureSummary, OoxmlSigningRequest,
        SecretCredential, SecurityProviders,
    };
    use rocx_store::{
        StoreRejection,
        ops::{find_element_in_part, sdt::is_signature_sdt},
    };
    use serde_json::json;

    use crate::CommandError;
    use crate::commands::{CommandRequest, builtin_registry};

    struct AllowSigProvider;
    impl OoxmlSignatureProvider for AllowSigProvider {
        fn inspect_signatures(
            &self,
            _package_bytes: &[u8],
            _limits: &ResourceLimits,
        ) -> Result<OoxmlSignatureSummary, EngineError> {
            Ok(OoxmlSignatureSummary::default())
        }

        fn verify_signatures(
            &self,
            _package_bytes: &[u8],
            _limits: &ResourceLimits,
        ) -> Result<OoxmlSignatureSummary, EngineError> {
            Ok(OoxmlSignatureSummary::default())
        }

        fn sign_package(
            &self,
            package_bytes: &[u8],
            _request: &OoxmlSigningRequest,
            _credential: Option<&SecretCredential>,
            _limits: &ResourceLimits,
        ) -> Result<Vec<u8>, EngineError> {
            Ok(package_bytes.to_vec())
        }

        fn authorize_signature_line_sdt(&self) -> Result<(), EngineError> {
            Ok(())
        }
    }

    let reg = builtin_registry();
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

    // Community rejects Signature Line SDT insertion at command boundary.
    let comm_err = reg
        .execute(
            &mut session,
            CommandRequest::new(
                CommandId::new("insert.contentControl").unwrap(),
                json!({
                    "kind": "signatureLine",
                    "inline": false,
                    "alias": "Sig1"
                }),
            ),
        )
        .expect_err("community must reject signatureLine command");
    assert!(matches!(
        comm_err,
        CommandError::Rejected(StoreRejection::InvalidOperation(ref m))
            if m == "digital signature content controls are not supported"
    ));

    // Attaching Pro OoxmlSignatureProvider enables full lifecycle via EditorSession + CommandRegistry.
    session.set_security_providers(
        SecurityProviders::community().with_signature(Arc::new(AllowSigProvider)),
    );
    let insert_out = reg
        .execute(
            &mut session,
            CommandRequest::new(
                CommandId::new("insert.contentControl").unwrap(),
                json!({
                    "kind": "signatureLine",
                    "inline": false,
                    "alias": "Signer"
                }),
            ),
        )
        .expect("pro must authorize signatureLine insertion");
    let sdt_id_u64 = insert_out.data["sdtId"].as_u64().expect("sdtId");
    let sdt_id = rocx_contracts::NodeId(sdt_id_u64);
    let sdt_el = find_element_in_part(session.package().main_part(), sdt_id).unwrap();
    assert!(is_signature_sdt(sdt_el));

    // form.toggleCheckbox on a signature SDT in Pro rejects as non-checkbox (not NodeNotFound).
    let toggle_pro_err = reg
        .execute(
            &mut session,
            CommandRequest::new(
                CommandId::new("form.toggleCheckbox").unwrap(),
                json!({ "sdtId": sdt_id_u64 }),
            ),
        )
        .expect_err("toggleCheckbox on signature SDT must reject");
    assert!(matches!(
        toggle_pro_err,
        CommandError::Rejected(StoreRejection::InvalidOperation(ref m))
            if m == "form.toggleCheckbox target must be a checkbox content control"
    ));

    // Property update and removal succeed via EditorSession when Pro provider is attached.
    reg.execute(
        &mut session,
        CommandRequest::new(
            CommandId::new("form.setProperties").unwrap(),
            json!({
                "sdtId": sdt_id_u64,
                "alias": "Updated Signer"
            }),
        ),
    )
    .expect("pro must authorize signature SDT property update");

    // Switching back to Community blocks toggleCheckbox and removal of existing signature SDT.
    session.set_security_providers(SecurityProviders::community());
    let toggle_comm_err = reg
        .execute(
            &mut session,
            CommandRequest::new(
                CommandId::new("form.toggleCheckbox").unwrap(),
                json!({ "sdtId": sdt_id_u64 }),
            ),
        )
        .expect_err("community must reject signature SDT in toggleCheckbox");
    assert!(matches!(
        toggle_comm_err,
        CommandError::Rejected(StoreRejection::InvalidOperation(ref m))
            if m == "digital signature content controls are not supported"
    ));
    let remove_comm_err = reg
        .execute(
            &mut session,
            CommandRequest::new(
                CommandId::new("form.removeControl").unwrap(),
                json!({ "sdtId": sdt_id_u64, "keepContent": false }),
            ),
        )
        .expect_err("community must reject signature SDT removal");
    assert!(matches!(
        remove_comm_err,
        CommandError::Rejected(StoreRejection::InvalidOperation(ref m))
            if m == "digital signature content controls are not supported"
    ));

    // Re-attaching Pro provider via security_providers_mut() also syncs and allows removal.
    session.security_providers_mut().signature = Arc::new(AllowSigProvider);
    reg.execute(
        &mut session,
        CommandRequest::new(
            CommandId::new("form.removeControl").unwrap(),
            json!({ "sdtId": sdt_id_u64, "keepContent": false }),
        ),
    )
    .expect("pro must authorize signature SDT removal");
    assert!(find_element_in_part(session.package().main_part(), sdt_id).is_none());
}
