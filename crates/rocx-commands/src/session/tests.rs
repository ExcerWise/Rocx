use std::path::PathBuf;

use kurbo::Point;
use rocx_contracts::ResourceLimits;
use rocx_i18n::{Locale, TextDirection};
use rocx_io::{FormatId, FormatRegistry, ImportOptions};
use rocx_layout::{CaretPosition, HitTestScope};
use rocx_store::{
    HeaderFooterKind, HeaderFooterType, LifecycleOp, OoxmlPackage, StoryScope, StyleDefinition,
    StyleKind, StyleOp, TransactionOptions, TreeDocOp, WML_NS,
};

use super::{EditorSession, SessionConfig, compute_package_text_summary};
use crate::selection::{CaretDirection, CaretMoveUnit, DocumentSelection};

fn assert_blank_session_layout_and_hit_test() {
    let mut session =
        EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
            .unwrap();
    assert!(session.requires_save_as());

    let initial_snap = session.snapshot();
    assert!(!initial_snap.dirty);
    assert!(initial_snap.requires_save_as);
    assert!(!initial_snap.can_undo);
    assert!(!initial_snap.can_redo);
    assert_eq!(initial_snap.page_count, 0);
    assert_eq!(initial_snap.word_count, 0);

    let p0 = session.store.body().index().paragraphs()[0];
    let part_id = session.store.package().main_part_id().clone();
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Hello world".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 5,
                },
            )
            .unwrap(),
        )
        .unwrap();

    assert_eq!(session.ensure_layout().unwrap().total_pages(), 1);
    assert!(session.cached_layout().is_some());

    let caret = session.caret_rect().unwrap().expect("caret rect");
    assert!(!session.selection_rects().unwrap().is_empty());

    let hit = session
        .hit_test(
            caret.page_index,
            Point::new(caret.x_pt, caret.y_pt + caret.height_pt * 0.5),
            HitTestScope::Body,
        )
        .unwrap()
        .expect("hit test");
    assert_eq!(hit.position.paragraph_id, p0);

    assert_session_snapshot_undo_redo_and_locale(&mut session);
}

fn assert_session_snapshot_undo_redo_and_locale(session: &mut EditorSession) {
    let snap = session.snapshot();
    assert!(snap.dirty);
    assert!(snap.can_undo);
    assert!(!snap.can_redo);
    assert_eq!(snap.page_count, 1);
    assert_eq!(snap.current_page_index, Some(0));
    assert_eq!(snap.word_count, 2);
    assert_eq!(snap.char_count, 11);
    assert_eq!(snap.char_count_no_spaces, 10);

    assert!(session.undo().is_some());
    let after_undo = session.snapshot();
    assert!(!after_undo.can_undo);
    assert!(after_undo.can_redo);
    assert_eq!(after_undo.word_count, 0);

    assert!(session.redo().is_some());
    assert_eq!(session.ensure_layout().unwrap().total_pages(), 1);
    assert_eq!(session.snapshot().word_count, 2);

    session.set_locale(Locale::Ar);
    assert_eq!(session.snapshot().direction, TextDirection::Rtl);
}

fn assert_import_save_as_rules() {
    let registry = FormatRegistry::with_builtin_codecs();
    let md_import = registry
        .import_bytes(
            &FormatId::Markdown,
            b"# Heading\n\nBody text.",
            &ImportOptions::default(),
        )
        .unwrap();
    let md_session = EditorSession::from_import_result(
        md_import,
        Some(PathBuf::from("notes.md")),
        SessionConfig::default(),
    )
    .unwrap();
    assert!(!md_session.requires_save_as());
    assert!(!md_session.snapshot().requires_save_as);
    assert!(!md_session.lifecycle().lossy_source);
    assert_eq!(md_session.lifecycle().opened_format, FormatId::Markdown);
    assert_eq!(
        md_session.lifecycle().source_path,
        Some(PathBuf::from("notes.md"))
    );

    assert!(super::is_native_editable_format(&FormatId::Odt));
    let seed_odt_pkg = OoxmlPackage::new_blank();
    let odt_art = registry
        .export_bytes(
            &FormatId::Odt,
            &rocx_io::ExportContext {
                package: &seed_odt_pkg,
                layout: None,
                fonts: None,
            },
            &rocx_io::ExportOptions::default(),
        )
        .expect("export minimal odt");
    let odt_import = registry
        .import_bytes(&FormatId::Odt, &odt_art.bytes, &ImportOptions::default())
        .unwrap();
    let odt_session = EditorSession::from_import_result(
        odt_import,
        Some(PathBuf::from("notes.odt")),
        SessionConfig::default(),
    )
    .unwrap();
    assert!(!odt_session.requires_save_as());
    assert!(!odt_session.snapshot().requires_save_as);
    assert!(!odt_session.lifecycle().lossy_source);
    assert_eq!(odt_session.lifecycle().opened_format, FormatId::Odt);
    assert_eq!(
        odt_session.lifecycle().source_path,
        Some(PathBuf::from("notes.odt"))
    );

    let odt_untitled = registry
        .import_bytes(&FormatId::Odt, &odt_art.bytes, &ImportOptions::default())
        .unwrap();
    let odt_untitled_session =
        EditorSession::from_import_result(odt_untitled, None, SessionConfig::default()).unwrap();
    assert!(odt_untitled_session.requires_save_as());

    assert!(super::is_native_editable_format(&FormatId::Hwpx));
    assert_eq!(
        EditorSession::infer_format_from_path(std::path::Path::new("report.hwpx")),
        Some(FormatId::Hwpx)
    );
    let hwpx_art = registry
        .export_bytes(
            &FormatId::Hwpx,
            &rocx_io::ExportContext {
                package: &seed_odt_pkg,
                layout: None,
                fonts: None,
            },
            &rocx_io::ExportOptions::default(),
        )
        .expect("export minimal hwpx");
    let hwpx_import = registry
        .import_bytes(&FormatId::Hwpx, &hwpx_art.bytes, &ImportOptions::default())
        .unwrap();
    let hwpx_session = EditorSession::from_import_result(
        hwpx_import,
        Some(PathBuf::from("report.hwpx")),
        SessionConfig::default(),
    )
    .unwrap();
    assert!(!hwpx_session.requires_save_as());
    assert_eq!(hwpx_session.lifecycle().opened_format, FormatId::Hwpx);

    let md_untitled = registry
        .import_bytes(
            &FormatId::Markdown,
            b"# Untitled",
            &ImportOptions::default(),
        )
        .unwrap();
    let md_untitled_session =
        EditorSession::from_import_result(md_untitled, None, SessionConfig::default()).unwrap();
    assert!(md_untitled_session.requires_save_as());

    let mut blank_sess = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let pdf_layout = blank_sess.ensure_layout_arc().unwrap();
    let pdf_art = registry
        .export_bytes(
            &FormatId::Pdf,
            &rocx_io::ExportContext {
                package: blank_sess.package(),
                layout: Some(pdf_layout.as_ref()),
                fonts: Some(blank_sess.fonts()),
            },
            &rocx_io::ExportOptions::default(),
        )
        .expect("export minimal pdf");
    let pdf_import = registry
        .import_bytes(&FormatId::Pdf, &pdf_art.bytes, &ImportOptions::default())
        .unwrap();
    let pdf_session = EditorSession::from_import_result(
        pdf_import,
        Some(PathBuf::from("notes.pdf")),
        SessionConfig::default(),
    )
    .unwrap();
    assert!(pdf_session.requires_save_as());
    assert!(pdf_session.lifecycle().lossy_source);
    assert_eq!(pdf_session.lifecycle().source_path, None);

    let docx_bytes = OoxmlPackage::new_blank().to_bytes().unwrap();
    let (docx_pkg, _) = OoxmlPackage::from_bytes(&docx_bytes, &ResourceLimits::DEFAULT).unwrap();
    let docx_session = EditorSession::from_package(
        docx_pkg,
        Some(PathBuf::from("report.docx")),
        SessionConfig::default(),
    )
    .unwrap();
    assert!(!docx_session.requires_save_as());
    assert!(!docx_session.snapshot().requires_save_as);

    let dotx_bytes = OoxmlPackage::new_blank_template().to_bytes().unwrap();
    let dotx_new_doc = registry
        .import_bytes(&FormatId::Dotx, &dotx_bytes, &ImportOptions::default())
        .unwrap();
    let dotx_doc_session = EditorSession::from_import_result(
        dotx_new_doc,
        Some(PathBuf::from("template.dotx")),
        SessionConfig::default(),
    )
    .unwrap();
    assert!(dotx_doc_session.requires_save_as());

    let dotx_edit = registry
        .import_bytes(
            &FormatId::Dotx,
            &dotx_bytes,
            &ImportOptions {
                template_open_mode: rocx_io::TemplateOpenMode::EditTemplate,
                ..ImportOptions::default()
            },
        )
        .unwrap();
    let dotx_edit_session = EditorSession::from_import_result(
        dotx_edit,
        Some(PathBuf::from("template.dotx")),
        SessionConfig::default(),
    )
    .unwrap();
    assert!(!dotx_edit_session.requires_save_as());
}

fn assert_non_ime_mutation_clears_active_ime() {
    let mut session = EditorSession::from_package(
        OoxmlPackage::new_blank(),
        Some(PathBuf::from("sync.docx")),
        SessionConfig::default(),
    )
    .unwrap();
    session.begin_ime_composition().unwrap();
    session.update_ime_composition("pre", 3).unwrap();
    assert!(session.ime().is_active());

    session
        .apply_style_op(
            StyleOp::CreateStyle(StyleDefinition::new(
                StyleKind::Paragraph,
                "NoteStyle",
                "Note Style",
            )),
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert!(!session.ime().is_active());
    assert!(!session.snapshot().is_composing);
    session.cancel_ime_composition().unwrap();
    assert_eq!(session.snapshot().char_count, 3);

    // Out-of-band transact_story on the composing story also closes and clears IME.
    let p0 = session.store().body().index().paragraphs()[0];
    session.begin_ime_composition().unwrap();
    session.update_ime_composition("Z", 1).unwrap();
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "A".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert!(!session.ime().is_active());
    assert!(!session.store().is_composing(&StoryScope::Body));
}

fn assert_clean_non_collapsed_commit_and_cancel() {
    let mut session = EditorSession::from_package(
        OoxmlPackage::new_blank(),
        Some(PathBuf::from("clean_del.docx")),
        SessionConfig::default(),
    )
    .unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "abcd".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    session.lifecycle_mut().dirty = false;
    session.lifecycle_mut().saved_revision = session.store().revision();

    let sel = DocumentSelection::new(
        StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p0,
            utf16_offset: 1,
        },
        CaretPosition {
            part_id,
            paragraph_id: p0,
            utf16_offset: 3,
        },
    )
    .unwrap();
    session.set_selection(sel.clone()).unwrap();
    session.begin_ime_composition().unwrap();
    session.cancel_ime_composition().unwrap();
    assert!(!session.snapshot().dirty);
    assert_eq!(session.snapshot().char_count, 4);

    session.set_selection(sel).unwrap();
    session.begin_ime_composition().unwrap();
    session.commit_ime_composition(None).unwrap();
    assert!(session.lifecycle().dirty);
    assert!(session.snapshot().dirty);
    assert_eq!(session.snapshot().char_count, 2);
}

fn assert_non_collapsed_commit_empty_sets_dirty_and_multi_para_replace() {
    let mut session = EditorSession::from_package(
        OoxmlPackage::new_blank(),
        Some(PathBuf::from("multi.docx")),
        SessionConfig::default(),
    )
    .unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Hello".to_owned(),
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p0,
                    offset: 5,
                    tail_style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let p1 = session.store().body().index().paragraphs()[1];
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p1,
                offset: 0,
                text: "World".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    session.lifecycle_mut().dirty = false;
    session.lifecycle_mut().saved_revision = session.store().revision();

    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 2,
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p1,
                    utf16_offset: 3,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session.begin_ime_composition().unwrap();
    session.update_ime_composition("X", 1).unwrap();
    session.commit_ime_composition(None).unwrap();
    assert!(session.lifecycle().dirty);
    assert_eq!(session.store().body().index().paragraphs().len(), 1);
    assert_eq!(session.snapshot().char_count, 5);

    // Cross-cell table selection refuses IME multi-para replacement without entering IME mode.
    let p_after = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertTable {
                anchor_block_id: p_after,
                insert_after: true,
                rows: 1,
                cols: 2,
                column_widths_twips: None,
                style_id: None,
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let paras = session.store().body().index().paragraphs().to_vec();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[1],
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: paras[2],
                    utf16_offset: 0,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let err = session.begin_ime_composition().unwrap_err();
    assert_eq!(
        err.control_error_code(),
        rocx_contracts::ControlErrorCode::Rejected
    );
    assert!(!session.ime().is_active());
}

fn check_macro_template_session(
    dir: &std::path::Path,
    registry: &FormatRegistry,
    cfg: SessionConfig,
    vba_id: rocx_contracts::PartId,
    vba_bytes: Vec<u8>,
) {
    use rocx_store::{
        CONTENT_TYPE_VBA_PROJECT, PackageKind, REL_TYPE_VBA_PROJECT, TargetMode, add_relationship,
        ensure_raw_part, has_vba_macros,
    };
    let mut dotm_pkg = OoxmlPackage::new_blank_macro_template();
    let dotm_main = dotm_pkg.main_part_id().clone();
    ensure_raw_part(
        &mut dotm_pkg,
        vba_id.clone(),
        CONTENT_TYPE_VBA_PROJECT,
        vba_bytes.clone(),
    )
    .unwrap();
    let _ = add_relationship(
        &mut dotm_pkg,
        Some(&dotm_main),
        REL_TYPE_VBA_PROJECT,
        "vbaProject.bin",
        TargetMode::Internal,
    )
    .unwrap();
    let dotm_path = dir.join("macro_tpl.dotm");
    let dotm_bytes = dotm_pkg.to_bytes().unwrap();
    std::fs::write(&dotm_path, &dotm_bytes).unwrap();

    let dotm_new_doc = registry
        .import_with_auto_detect(&dotm_bytes, Some("dotm"), None, &ImportOptions::default())
        .unwrap();
    let tpl_session =
        EditorSession::from_import_result(dotm_new_doc, Some(dotm_path.clone()), cfg.clone())
            .unwrap();
    assert_eq!(tpl_session.lifecycle().opened_format, FormatId::Docx);
    assert_eq!(tpl_session.package().package_kind(), PackageKind::Document);
    assert!(!has_vba_macros(tpl_session.package()));
    assert!(tpl_session.requires_save_as());

    let dotm_edit = registry
        .import_with_auto_detect(
            &dotm_bytes,
            Some("dotm"),
            None,
            &ImportOptions {
                template_open_mode: rocx_io::TemplateOpenMode::EditTemplate,
                ..ImportOptions::default()
            },
        )
        .unwrap();
    let mut dotm_edit_session =
        EditorSession::from_import_result(dotm_edit, Some(dotm_path), cfg).unwrap();
    assert_eq!(dotm_edit_session.lifecycle().opened_format, FormatId::Dotm);
    assert_eq!(
        dotm_edit_session.package().package_kind(),
        PackageKind::MacroTemplate
    );
    assert!(!dotm_edit_session.requires_save_as());
    assert_eq!(
        dotm_edit_session.package().raw_part(&vba_id),
        Some(vba_bytes.as_slice())
    );

    let dotm_as_docx = dir.join("from_dotm.docx");
    let dotm_save_as_docx = dotm_edit_session
        .save_to_path_with_format_detailed(&dotm_as_docx, FormatId::Docx, true)
        .unwrap();
    assert_eq!(
        dotm_save_as_docx.stripped_categories,
        vec!["embeddedObjectsAndMacros".to_owned()]
    );
    assert_eq!(dotm_edit_session.lifecycle().opened_format, FormatId::Docx);
    assert_eq!(
        dotm_edit_session.package().package_kind(),
        PackageKind::Document
    );
    assert!(!has_vba_macros(dotm_edit_session.package()));
    assert!(
        super::inspect_save_loss_categories(&FormatId::Docx, dotm_edit_session.package())
            .is_empty()
    );
}

mod docm_dotm_session;
mod master_inserts_between;
mod next_session_document;
