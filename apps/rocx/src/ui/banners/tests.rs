use std::path::PathBuf;

use rocx_commands::{EditorSession, SessionConfig};
use rocx_contracts::{ImportWarning, ImportWarningKind, ResourceLimits, TemplateTargetPolicy};
use rocx_fonts::{BorrowedTextMeasurer, DiscoveryMode, FontRegistry};
use rocx_i18n::Locale;
use rocx_io::{FormatRegistry, ImportOptions};
use rocx_layout::{LayoutOptions, layout_document_full};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_SETTINGS, OoxmlPackage, TemplateUpdateOutcome,
    WarningCollector, build_ooxml_part, ensure_part, ensure_settings_part, read_xml_bounded,
};

use super::{
    BannerKind, BannerTone, collect_document_banners, detect_missing_fonts,
    format_missing_fonts_banner,
};
use crate::profile::{DesktopSettings, ProfilePaths, ProfilePathsDesktopExt as _};
use crate::state::DocumentWindowState;

fn package_with_body_and_settings(body_xml: &str, settings_xml: &str) -> OoxmlPackage {
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut pkg = session.package().clone();
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>{body_xml}</w:body>
            </w:document>"#
    );
    let mut warnings = WarningCollector::new(32);
    let raw_doc = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::default()).unwrap();
    let doc_part = build_ooxml_part(
        pkg.main_part_id().clone(),
        CONTENT_TYPE_DOCUMENT_MAIN,
        &raw_doc,
        &mut warnings,
    )
    .unwrap();
    ensure_part(&mut pkg, doc_part).unwrap();

    if !settings_xml.is_empty() {
        let settings_id = ensure_settings_part(&mut pkg).unwrap();
        let full_settings = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
                <w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">{settings_xml}</w:settings>"#
        );
        let raw_settings =
            read_xml_bounded(full_settings.as_bytes(), &ResourceLimits::default()).unwrap();
        let settings_part = build_ooxml_part(
            settings_id,
            CONTENT_TYPE_SETTINGS,
            &raw_settings,
            &mut warnings,
        )
        .unwrap();
        ensure_part(&mut pkg, settings_part).unwrap();
    }
    let bytes = pkg.to_bytes().unwrap();
    let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    reloaded
}

#[test]
fn missing_fonts_detector_flags_truly_missing_fonts_and_skips_metric_twins() {
    let twin_runs = [
            "Calibri",
            "Times New Roman",
            "Arial",
            "Courier New",
            "Cambria",
            "Segoe UI",
            "Century Gothic",
        ]
        .into_iter()
        .map(|fam| {
            format!(
                r#"<w:r><w:rPr><w:rFonts w:ascii="{fam}" w:hAnsi="{fam}"/></w:rPr><w:t>Twin {fam}</w:t></w:r>"#
            )
        })
        .collect::<Vec<_>>()
        .join("");

    let pkg = package_with_body_and_settings(
        &format!(
            r#"<w:p>{twin_runs}<w:r><w:rPr><w:rFonts w:ascii="NonExistentCorporateFont" w:hAnsi="NonExistentCorporateFont" w:eastAsia="UnusedMissingCjk"/></w:rPr><w:t>Custom body</w:t></w:r></w:p>"#
        ),
        "",
    );
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = BorrowedTextMeasurer::new(&fonts);
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();

    let missing = detect_missing_fonts(&pkg, &layout, &fonts);
    assert_eq!(missing, vec!["NonExistentCorporateFont".to_owned()]);

    let notice = format_missing_fonts_banner(Locale::En, &missing).unwrap();
    assert!(notice.contains("NonExistentCorporateFont"));
}

#[test]
fn document_banners_reflect_call1_call2_and_call4_policies() {
    let pkg = package_with_body_and_settings(
        r#"<w:p><w:r><w:t>Body</w:t></w:r></w:p>"#,
        r#"<w:trackRevisions/><w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
    );
    let session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-banner-test")),
        DesktopSettings::default(),
        TemplateUpdateOutcome::RequiresUserConsent {
            raw_target: "outside.dotx".to_owned(),
            local_path: PathBuf::from("outside.dotx"),
        },
        true,
    );
    let banners = collect_document_banners(&state, &[]);
    assert!(
        banners
            .iter()
            .any(|b| b.kind == BannerKind::TrackedChanges && b.tone == BannerTone::Info)
    );
    let consent = banners
        .iter()
        .find(|b| b.kind == BannerKind::TemplateConsent)
        .expect("Call 2 consent banner must render");
    let action = consent.primary_action.as_ref().unwrap();
    assert_eq!(action.slot_id, "file.updateAttachedTemplate");
    assert_eq!(action.payload.as_ref().unwrap()["confirm"], true);

    // Call 2 Blocked policy.
    state.template_update = TemplateUpdateOutcome::Blocked {
        raw_target: "https://evil.example/evil.dotx".to_owned(),
        policy: TemplateTargetPolicy::BlockRemote,
        reason: "remote HTTP/HTTPS template blocked".to_owned(),
    };
    let blocked_banners = collect_document_banners(&state, &[]);
    assert!(
        blocked_banners
            .iter()
            .any(|b| b.kind == BannerKind::TemplateBlocked && b.tone == BannerTone::Warning)
    );

    // Native Markdown does not emit Call 4 LossyImport banner.
    let registry = FormatRegistry::with_builtin_codecs();
    let md_import = registry
        .import_with_auto_detect(
            b"# Heading\n\nNative text",
            Some("md"),
            None,
            &ImportOptions::default(),
        )
        .unwrap();
    let md_session = EditorSession::from_import_result(
        md_import,
        Some(PathBuf::from("notes.md")),
        SessionConfig::default(),
    )
    .unwrap();
    let mut md_state = DocumentWindowState::from_startup(
        md_session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-banner-md-test")),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let native_md_banners = collect_document_banners(&md_state, &[]);
    assert!(
        !native_md_banners
            .iter()
            .any(|b| b.kind == BannerKind::LossyImport)
    );

    // Native ODT does not emit Call 4 LossyImport banner either.
    let odt_artifact = registry
        .export_bytes(
            &rocx_io::FormatId::Odt,
            &rocx_io::ExportContext {
                package: md_state.session.package(),
                layout: None,
                fonts: None,
            },
            &rocx_io::ExportOptions::default(),
        )
        .unwrap();
    let odt_import = registry
        .import_with_auto_detect(
            &odt_artifact.bytes,
            Some("odt"),
            None,
            &ImportOptions::default(),
        )
        .unwrap();
    let odt_session = EditorSession::from_import_result(
        odt_import,
        Some(PathBuf::from("notes.odt")),
        SessionConfig::default(),
    )
    .unwrap();
    let odt_state = DocumentWindowState::from_startup(
        odt_session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-banner-odt-test")),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let native_odt_banners = collect_document_banners(&odt_state, &[]);
    assert!(
        !native_odt_banners
            .iter()
            .any(|b| b.kind == BannerKind::LossyImport)
    );

    // Call 4 lossy PDF import + warning.
    let mut seed_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    seed_session.ensure_layout().unwrap();
    let pdf_artifact = registry
        .export_bytes(
            &rocx_io::FormatId::Pdf,
            &rocx_io::ExportContext {
                package: seed_session.package(),
                layout: seed_session.cached_layout().map(std::sync::Arc::as_ref),
                fonts: None,
            },
            &rocx_io::ExportOptions::default(),
        )
        .unwrap();
    let pdf_import = registry
        .import_with_auto_detect(
            &pdf_artifact.bytes,
            Some("pdf"),
            None,
            &ImportOptions::default(),
        )
        .unwrap();
    let mut pdf_session = EditorSession::from_import_result(
        pdf_import,
        Some(PathBuf::from("scan.pdf")),
        SessionConfig::default(),
    )
    .unwrap();
    pdf_session
        .lifecycle_mut()
        .import_warnings
        .push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: None,
            message: "PDF vector rule approximated".to_owned(),
        });
    let mut pdf_state = DocumentWindowState::from_startup(
        pdf_session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-banner-pdf-test")),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let pdf_banners = collect_document_banners(&pdf_state, &[]);
    let lossy = pdf_banners
        .iter()
        .find(|b| b.kind == BannerKind::LossyImport)
        .expect("Call 4 lossy Save As reminder banner expected");
    assert_eq!(
        lossy.primary_action.as_ref().unwrap().slot_id,
        "file.saveAs"
    );
    assert!(
        pdf_banners
            .iter()
            .any(|b| b.kind == BannerKind::ImportWarnings)
    );

    // Dismissing hides the banner cleanly.
    pdf_state.dismissed_banners.lossy_import = true;
    let after_dismiss = collect_document_banners(&pdf_state, &[]);
    assert!(
        !after_dismiss
            .iter()
            .any(|b| b.kind == BannerKind::LossyImport)
    );

    // Non-template banner activation propagates Disabled / Error outcomes into `last_status_banner`.
    let disabled_res = crate::chrome_router::ChromeActivationResult::Disabled {
        slot_id: "file.saveAs",
        reason_key: "disabledReason.viewing",
        reason: "This document is open for viewing".to_owned(),
    };
    assert!(!super::apply_banner_activation_outcome(
        &mut md_state,
        "file.saveAs",
        &disabled_res
    ));
    assert_eq!(
        md_state.chrome.last_status_banner.as_deref(),
        Some("This document is open for viewing")
    );

    let err_res = crate::chrome_router::ChromeActivationResult::Error {
        slot_id: "file.saveAs",
        message: "Save As failed".to_owned(),
    };
    assert!(!super::apply_banner_activation_outcome(
        &mut md_state,
        "file.saveAs",
        &err_res
    ));
    assert_eq!(
        md_state.chrome.last_status_banner.as_deref(),
        Some("Save As failed")
    );

    // All banner keys resolve cleanly across all 14 locales.
    for locale in Locale::ALL {
        let cat = rocx_i18n::catalog(locale);
        for key in [
            "banners.ignore",
            "banners.importWarningMultiple",
            "banners.importWarningSingle",
            "banners.importedDocumentName",
            "banners.lossyImport",
            "banners.templateBlocked",
            "banners.templateConsent",
            "banners.trackedChangesActive",
            "banners.updateStyles",
            "common.dismiss",
            "odtSave.savedStrippedBanner",
        ] {
            let val = cat.translate(key);
            assert!(
                cat.get(key).is_some() && !val.starts_with("??"),
                "missing banner key `{key}` in {locale:?}"
            );
        }
    }
}

#[test]
fn versioning_warning_banner_surfaces_and_dismisses_and_tracked_banner_reflects_phase2() {
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_contracts::MarkupViewMode;
    use rocx_versioning::{VersionLock, VersionStore, VersionStoreConfig};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rocx-banner-ver-{nanos}"));
    let profile_dir = dir.join("profile");
    let profile = ProfilePaths::from_root(&profile_dir);
    let settings = profile.ensure_initialized().unwrap();
    let versions_dir = profile_dir.join("versions");
    let vstore =
        Arc::new(VersionStore::new(VersionStoreConfig::with_versions_root(&versions_dir)).unwrap());

    let pkg = package_with_body_and_settings(
        r#"<w:p><w:r><w:t>Tracked body</w:t></w:r></w:p>"#,
        r#"<w:trackRevisions/>"#,
    );
    let mut session = EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            version_store: Some(vstore),
            ..SessionConfig::default()
        },
    )
    .unwrap();
    session.set_markup_mode(MarkupViewMode::AllMarkup);

    // First save binds path so `version_doc_key()` resolves deterministically.
    let doc_path = dir.join("tracked.docx");
    session.save_to_path(&doc_path).unwrap();
    assert!(session.last_versioning_warning().is_none());

    // Hold lock externally so next save emits a non-fatal versioning warning.
    let key = session.version_doc_key().unwrap();
    let _held = VersionLock::try_acquire(&versions_dir, &key).unwrap();
    session.save_to_path(&doc_path).unwrap();
    assert!(session.last_versioning_warning().is_some());

    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let banners = collect_document_banners(&state, &[]);
    let tracked = banners
        .iter()
        .find(|b| b.kind == BannerKind::TrackedChanges)
        .expect("TrackedChanges banner present");
    assert_eq!(tracked.tone, BannerTone::Info);
    assert!(
        !tracked.message.contains("final markup"),
        "Phase 2 TrackedChanges banner must not claim final-markup-only rendering: {}",
        tracked.message
    );
    assert!(tracked.message.contains("All Markup"));

    let ver_warn = banners
        .iter()
        .find(|b| b.kind == BannerKind::VersioningWarning)
        .expect("VersioningWarning banner must appear on non-fatal lock contention");
    assert_eq!(ver_warn.tone, BannerTone::Warning);
    assert!(ver_warn.dismissible);

    super::dismiss_banner(&mut state, BannerKind::VersioningWarning);
    let after_dismiss = collect_document_banners(&state, &[]);
    assert!(
        !after_dismiss
            .iter()
            .any(|b| b.kind == BannerKind::VersioningWarning)
    );

    drop(_held);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn missing_font_detection_and_template_banner_branches_cover_edge_cases() {
    assert_eq!(super::format_missing_fonts_banner(Locale::En, &[]), None);
    let one = super::format_missing_fonts_banner(Locale::En, &["MissingFontX".to_owned()])
        .expect("single missing font banner");
    assert!(one.contains("MissingFontX"));

    let many: Vec<String> = (0..10)
        .map(|i| format!("ExtremelyLongFontName_{i:02}"))
        .collect();
    assert!(super::format_missing_fonts_banner(Locale::En, &many).is_some());

    let pkg = package_with_body_and_settings(
        r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="NonExistentFont999"/></w:rPr><w:t>Hello</w:t></w:r></w:p>"#,
        "",
    );
    let mut s = EditorSession::from_package(pkg.clone(), None, SessionConfig::default()).unwrap();
    s.ensure_layout().unwrap();
    let layout = s.cached_layout().unwrap().clone();
    let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
    let missing = super::detect_missing_fonts(&pkg, &layout, &fonts);
    assert!(missing.iter().any(|f| f == "NonExistentFont999"));

    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-banner-tpl-edges"));
    let mut ws = DocumentWindowState::from_startup(
        s,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::Blocked {
            raw_target: "http://evil.invalid/t.dotx".to_owned(),
            policy: TemplateTargetPolicy::BlockRemote,
            reason: "blocked remote".to_owned(),
        },
        false,
    );
    let blocked_banners = collect_document_banners(&ws, &missing);
    assert!(
        blocked_banners
            .iter()
            .any(|b| b.kind == BannerKind::TemplateBlocked)
    );
    assert!(
        blocked_banners
            .iter()
            .any(|b| b.kind == BannerKind::MissingFonts)
    );

    ws.template_update = TemplateUpdateOutcome::RequiresUserConsent {
        local_path: PathBuf::from("trusted.dotx"),
        raw_target: "trusted.dotx".to_owned(),
    };
    let consent_banners = collect_document_banners(&ws, &[]);
    assert!(
        consent_banners
            .iter()
            .any(|b| b.kind == BannerKind::TemplateConsent)
    );
}

#[test]
fn sandbox_failure_banner_exposes_retry_actions_and_dismiss_clears_pending_retry() {
    use rocx_sandbox::{RetryTier, SandboxFailureKind};

    use super::dismiss_banner;
    use crate::state::PendingSandboxRetry;

    let s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-banner-sb-retry"));
    let mut ws = DocumentWindowState::from_startup(
        s,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    for kind in [
        SandboxFailureKind::TimedOut,
        SandboxFailureKind::MemoryLimitExceeded,
    ] {
        ws.pending_sandbox_retry = Some(PendingSandboxRetry {
            path: PathBuf::from("hostile.docx"),
            kind,
            detail: "limit hit".to_owned(),
            last_tier: RetryTier::Standard,
            skip_embedded_media: false,
        });
        let banners = collect_document_banners(&ws, &[]);
        let sb = &banners[0];
        assert_eq!(sb.kind, BannerKind::SandboxLoadFailed);
        assert_eq!(sb.tone, BannerTone::Error);
        assert_eq!(
            sb.primary_action.as_ref().map(|a| a.slot_id),
            Some("sandbox.retryHigherLimits")
        );
        assert_eq!(
            sb.secondary_action.as_ref().map(|a| a.slot_id),
            Some("sandbox.retrySkipMedia")
        );

        ws.pending_sandbox_retry.as_mut().unwrap().last_tier = RetryTier::Elevated;
        let elevated = collect_document_banners(&ws, &[]);
        assert_eq!(
            elevated[0].primary_action.as_ref().map(|a| a.slot_id),
            Some("sandbox.retry")
        );
        assert_eq!(
            elevated[0].secondary_action.as_ref().map(|a| a.slot_id),
            Some("sandbox.retrySkipMedia")
        );
    }

    ws.pending_sandbox_retry = Some(PendingSandboxRetry {
        path: PathBuf::from("crash.docx"),
        kind: SandboxFailureKind::WorkerCrashed,
        detail: "stack overflow".to_owned(),
        last_tier: RetryTier::Standard,
        skip_embedded_media: false,
    });
    let crash_banners = collect_document_banners(&ws, &[]);
    assert_eq!(
        crash_banners[0].primary_action.as_ref().map(|a| a.slot_id),
        Some("sandbox.retrySkipMedia")
    );
    assert_eq!(
        crash_banners[0]
            .secondary_action
            .as_ref()
            .map(|a| a.slot_id),
        Some("sandbox.retry")
    );

    ws.pending_sandbox_retry
        .as_mut()
        .unwrap()
        .skip_embedded_media = true;
    let skip_media_banners = collect_document_banners(&ws, &[]);
    assert_eq!(
        skip_media_banners[0]
            .primary_action
            .as_ref()
            .map(|a| a.slot_id),
        Some("sandbox.retry")
    );
    assert!(skip_media_banners[0].secondary_action.is_none());

    ws.pending_sandbox_retry = Some(PendingSandboxRetry {
        path: PathBuf::from("missing.docx"),
        kind: SandboxFailureKind::SandboxUnavailable,
        detail: "missing worker".to_owned(),
        last_tier: RetryTier::Standard,
        skip_embedded_media: false,
    });
    let unavail = collect_document_banners(&ws, &[]);
    assert_eq!(
        unavail[0].primary_action.as_ref().map(|a| a.slot_id),
        Some("sandbox.retry")
    );
    assert!(unavail[0].secondary_action.is_none());

    dismiss_banner(&mut ws, BannerKind::SandboxLoadFailed);
    assert!(ws.dismissed_banners.sandbox_load_failed);
    assert!(ws.pending_sandbox_retry.is_none());
    assert!(
        collect_document_banners(&ws, &[])
            .iter()
            .all(|b| b.kind != BannerKind::SandboxLoadFailed)
    );
}

#[test]
fn import_warnings_banner_exposes_details_button_beside_dismiss() {
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut ws = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(PathBuf::from("prof")),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    ws.session
        .lifecycle_mut()
        .import_warnings
        .push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some("word/document.xml".to_owned()),
            message: "Unsupported SmartArt converted".to_owned(),
        });
    for kind in [ImportWarningKind::Truncated, ImportWarningKind::Repair] {
        ws.session
            .lifecycle_mut()
            .import_warnings
            .push(ImportWarning {
                kind,
                part: None,
                message: "word/diagnostic.xml".into(),
            });
    }
    let banners = collect_document_banners(&ws, &[]);
    let warn_banner = banners
        .iter()
        .find(|b| b.kind == BannerKind::ImportWarnings)
        .expect("import warnings banner");
    assert!(warn_banner.message.contains("incomplete"));
    assert!(!warn_banner.message.contains("SmartArt") && !warn_banner.message.contains("word/"));
    assert_eq!(ws.session.lifecycle().import_warnings.len(), 3);
    assert!(warn_banner.dismissible);
    assert_eq!(
        warn_banner.primary_action.as_ref().map(|a| a.slot_id),
        Some("ui.openImportNotices")
    );
}
