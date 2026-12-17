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

#[test]
fn master_inserts_between_owned_blocks_respect_locks_and_boundaries() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    for _ in 0..2 {
        session
            .execute_command(crate::CommandRequest::new(
                rocx_contracts::CommandId::new("edit.splitParagraph").unwrap(),
                serde_json::json!({}),
            ))
            .unwrap();
    }
    let pkg = session.package();
    let blocks = super::capture_body_top_blocks(pkg);
    let before = [blocks[0].clone(), blocks[2].clone()];
    let first = blocks[0].0;
    let inserted = blocks[1].0;
    let last = blocks[2].0;
    let mut master = super::MasterExpansionState {
        expanded: true,
        entries: vec![super::ExpandedSubdocState {
            rel_id: "rId1".into(),
            target_path: "chapter.docx".into(),
            resolved_path: PathBuf::from("chapter.docx"),
            locked: true,
            os_read_only: false,
            dirty: false,
            original_package: pkg.clone(),
            owned_block_ids: vec![first, last],
            leading_break_id: None,
            trailing_break_id: None,
        }],
        ..Default::default()
    };
    assert!(
        super::reconcile_master_expansion_after_body_edit(&mut master, &before, pkg, None, true)
            .is_err()
    );
    assert!(!master.entries[0].dirty);
    master.entries[0].locked = false;
    super::reconcile_master_expansion_after_body_edit(&mut master, &before, pkg, None, true)
        .unwrap();
    assert_eq!(master.entries[0].owned_block_ids, [first, inserted, last]);
    assert!(master.entries[0].dirty);

    master.entries[0].owned_block_ids = vec![first];
    master.entries[0].trailing_break_id = Some(last);
    super::reconcile_master_expansion_after_body_edit(&mut master, &before, pkg, None, true)
        .unwrap();
    assert_eq!(master.entries[0].owned_block_ids, [first, inserted]);

    assert!(super::validate_expanded_block_owners(&[vec![]], &[]).is_err());
    assert!(
        super::validate_expanded_block_owners(&[vec![first, last]], &[Some(0), None, Some(0)])
            .is_err()
    );
}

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

#[test]
fn session_syncs_incremental_layout_hit_tests_and_tracks_lossy_save_as() {
    assert_blank_session_layout_and_hit_test();
    assert_import_save_as_rules();
}

#[test]
fn session_line_navigation_and_ime_selection_replacement_work_accurately() {
    let mut session = EditorSession::from_package(
        OoxmlPackage::new_blank(),
        Some(PathBuf::from("lines.docx")),
        SessionConfig::default(),
    )
    .unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.store().package().main_part_id().clone();
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "First line".to_owned(),
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p0,
                    offset: 10,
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
                text: "Second line".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 3,
            },
        ))
        .unwrap();
    session
        .move_caret(
            crate::selection::CaretMoveUnit::Line,
            crate::selection::CaretDirection::Down,
            false,
        )
        .unwrap();
    assert_eq!(session.selection().focus().paragraph_id, p1);
    session
        .move_caret(
            crate::selection::CaretMoveUnit::Line,
            crate::selection::CaretDirection::Up,
            false,
        )
        .unwrap();
    assert_eq!(session.selection().focus().paragraph_id, p0);

    // Non-collapsed IME start + cancel restores original text & selection.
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
    session.begin_ime_composition().unwrap();
    session.update_ime_composition("Draft", 5).unwrap();
    session.cancel_ime_composition().unwrap();
    assert_eq!(session.snapshot().word_count, 4);
    assert_eq!(session.selection().ordered_range().end.utf16_offset, 5);
}

#[test]
fn session_ime_lifecycle_commits_and_rolls_back_and_excludes_vanish_from_counts() {
    let mut session = EditorSession::from_package(
        OoxmlPackage::new_blank(),
        Some(PathBuf::from("clean.docx")),
        SessionConfig::default(),
    )
    .unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.store().package().main_part_id().clone();

    session.begin_ime_composition().unwrap();
    session.update_ime_composition("ni", 2).unwrap();
    session.update_ime_composition("你好", 2).unwrap();
    session.commit_ime_composition(None).unwrap();
    assert!(!session.ime().is_active());
    assert!(session.snapshot().dirty);
    assert_eq!(session.snapshot().char_count, 2);

    // Cancelled IME composition rolls back to pre-composition text.
    session.begin_ime_composition().unwrap();
    session.update_ime_composition("TMP", 3).unwrap();
    assert!(session.snapshot().is_composing);
    session.cancel_ime_composition().unwrap();
    assert!(!session.snapshot().is_composing);
    assert_eq!(session.snapshot().char_count, 2);

    // Vanished runs are excluded from snapshot word/char totals.
    let vanished_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Visible</w:t></w:r><w:r><w:rPr><w:vanish/></w:rPr><w:t>Secret</w:t></w:r></w:p></w:body></w:document>"#
    );
    let _ = (p0, part_id);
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
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), vanished_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let (vanish_pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let vanish_session =
        EditorSession::from_package(vanish_pkg, None, SessionConfig::default()).unwrap();
    let vsnap = vanish_session.snapshot();
    assert_eq!(vsnap.word_count, 1);
    assert_eq!(vsnap.char_count, 7);
}

#[test]
fn session_cross_story_undo_redo_without_selection_mark_preserves_story_part_parity() {
    let mut session = EditorSession::from_package(
        OoxmlPackage::new_blank(),
        Some(PathBuf::from("cross.docx")),
        SessionConfig::default(),
    )
    .unwrap();
    let body_p = session.store().body().index().paragraphs()[0];
    let body_part = session.package().main_part_id().clone();
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 0,
                text: "Body text".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    let hdr_mc = session
        .apply_lifecycle_op(
            &LifecycleOp::CreateHeaderFooter {
                section_index: 0,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    let hdr_scope = hdr_mc.story.expect("header story");
    let hdr_p = session
        .store_mut()
        .story_store(hdr_scope.clone())
        .unwrap()
        .index()
        .paragraphs()[0];
    session
        .transact_story(
            hdr_scope.clone(),
            [TreeDocOp::InsertText {
                paragraph_id: hdr_p,
                offset: 0,
                text: "Header".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    // Caret stays in Body while undoing a HeaderFooter tx that has selection: None.
    let undone = session.undo().expect("undo header edit");
    assert_eq!(undone.selection, None);
    assert_eq!(session.selection().story(), &StoryScope::Body);
    assert_eq!(session.selection().part_id(), &body_part);
    session
        .move_caret(CaretMoveUnit::Char, CaretDirection::Right, false)
        .unwrap();
    session.begin_ime_composition().unwrap();
    session.commit_ime_composition(Some("!")).unwrap();
    assert_eq!(session.selection().story(), &StoryScope::Body);

    // Redoing or undoing while body was active remains consistent.
    assert!(session.undo().is_some());
    let redone = session.redo().unwrap();
    assert_eq!(redone.story, Some(StoryScope::Body));
    assert_eq!(session.selection().part_id(), &body_part);

    // Move caret into header; undoing a Body tx (selection: None) preserves HeaderFooter story,
    // and undoing CreateHeaderFooter itself falls back cleanly to Body.
    session.set_story_and_collapse(hdr_scope.clone()).unwrap();
    assert_eq!(session.selection().story(), &hdr_scope);
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 0,
                text: "X".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let _ = session.undo().unwrap();
    assert_eq!(session.selection().story(), &hdr_scope);
    session
        .move_caret(CaretMoveUnit::Char, CaretDirection::Right, false)
        .unwrap();

    // Undo the prior Body IME commit -> still stays in header.
    let _ = session.undo().unwrap();
    assert_eq!(session.selection().story(), &hdr_scope);

    // Undo header creation while caret sits in header -> falls back to Body.
    let _ = session.undo().unwrap();
    assert_eq!(session.selection().story(), &StoryScope::Body);
    assert_eq!(session.selection().part_id(), &body_part);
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

#[test]
fn session_ime_syncs_across_non_ime_mutations_and_multi_para_selection() {
    assert_non_ime_mutation_clears_active_ime();
    assert_clean_non_collapsed_commit_and_cancel();
    assert_non_collapsed_commit_empty_sets_dirty_and_multi_para_replace();
}

#[test]
fn session_text_summary_treats_inline_drawing_textboxes_as_word_separators() {
    let body_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><w:body><w:p><w:r><w:t>Hello</w:t></w:r><w:r><w:drawing><wp:inline><wp:extent cx="1828800" cy="914400"/><wp:docPr id="1" name="Box"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>Box</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></w:r><w:r><w:t>World</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p></w:body></w:document>"#
    );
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
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS
    );
    let bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), body_xml.as_bytes()),
        (
            "word/styles.xml".to_owned(),
            format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        (
            "word/settings.xml".to_owned(),
            format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let summary = compute_package_text_summary(&pkg);
    assert_eq!(summary.word_count, 2);
    assert_eq!(summary.char_count, 10);
}

#[test]
fn empty_undo_stack_clears_zero_edit_active_ime_composition() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!session.store().can_undo());
    session.begin_ime_composition().unwrap();
    assert!(session.ime().is_active());
    assert!(session.undo().is_none());
    assert!(!session.ime().is_active());
    assert!(!session.snapshot().is_composing);
}

#[test]
fn empty_redo_stack_clears_zero_edit_active_ime_composition() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!session.store().can_redo());
    session.begin_ime_composition().unwrap();
    assert!(session.ime().is_active());
    assert!(session.redo().is_none());
    assert!(!session.ime().is_active());
    assert!(!session.snapshot().is_composing);
}

#[test]
fn tracked_ime_supports_cjk_commit_cancel_undo_and_all_markup_offsets() {
    use rocx_contracts::{MarkupViewMode, ResourceLimits};
    use rocx_store::{ops::find_element_in_part, project_final_paragraph_text};

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:del w:id="1" w:author="Bob" w:date="2026-11-22T00:00:00Z"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del><w:r><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"#
    );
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
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let bytes = rocx_store::write_zip_deterministic(&[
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
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    session.set_markup_mode(MarkupViewMode::AllMarkup);
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 9,
            },
        ))
        .unwrap();
    session.begin_ime_composition().unwrap();
    session.update_ime_composition("に", 1).unwrap();
    assert_eq!(session.ime().active().unwrap().start_utf16, 9);
    assert_eq!(session.ime().active().unwrap().preedit_utf16_len, 1);
    assert_eq!(
        session.project_paragraph_text(
            find_element_in_part(session.package().main_part(), p0).unwrap()
        ),
        "old Helloに"
    );
    session.cancel_ime_composition().unwrap();
    assert!(!session.snapshot().dirty);
    assert_eq!(
        session.project_paragraph_text(
            find_element_in_part(session.package().main_part(), p0).unwrap()
        ),
        "old Hello"
    );

    session.begin_ime_composition().unwrap();
    session.update_ime_composition("にほん", 3).unwrap();
    assert_eq!(session.ime().active().unwrap().start_utf16, 9);
    assert_eq!(session.ime().active().unwrap().preedit_utf16_len, 3);
    session.commit_ime_composition(Some("日本")).unwrap();
    assert!(!session.ime().is_active());
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(session.package().main_part(), p0).unwrap()
        ),
        "Hello日本"
    );
    assert_eq!(
        session.project_paragraph_text(
            find_element_in_part(session.package().main_part(), p0).unwrap()
        ),
        "old Hello日本"
    );
    assert_eq!(session.selection().focus().utf16_offset, 11);

    // Single undo reverts tracked IME commit cleanly.
    assert!(session.undo().is_some());
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(session.package().main_part(), p0).unwrap()
        ),
        "Hello"
    );
    assert_eq!(session.selection().focus().utf16_offset, 9);

    // Non-collapsed selection replacement via IME in AllMarkup tracks both <w:del> and <w:ins> atomically.
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 4,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 9,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session.begin_ime_composition().unwrap();
    session.update_ime_composition("せかい", 3).unwrap();
    session.commit_ime_composition(Some("世界")).unwrap();
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(session.package().main_part(), p0).unwrap()
        ),
        "世界"
    );
    assert!(session.undo().is_some());
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(session.package().main_part(), p0).unwrap()
        ),
        "Hello"
    );
}

#[test]
fn odt_save_records_canonical_docx_bytes_in_version_store_never_odt_bytes() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_contracts::CommandId;
    use rocx_versioning::{VersionKind, VersionStore, VersionStoreConfig};

    static SEQ: AtomicU64 = AtomicU64::new(1);
    let root = std::env::temp_dir().join(format!(
        "rust_docx_session_odt_vstore_{}_{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let versions_root = root.join("versions");
    std::fs::create_dir_all(&root).unwrap();
    let vstore = Arc::new(
        VersionStore::new(VersionStoreConfig::with_versions_root(&versions_root)).unwrap(),
    );

    let mut session = EditorSession::new_blank(SessionConfig {
        version_store: Some(Arc::clone(&vstore)),
        ..SessionConfig::default()
    })
    .unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Clean ODT content".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    let clean_odt = root.join("clean.odt");
    let saved_clean = session.save_to_path(&clean_odt).unwrap();
    let disk_clean = std::fs::read(&saved_clean).unwrap();
    let disk_clean_zip =
        rocx_store::read_zip_bounded(&disk_clean, &ResourceLimits::DEFAULT).unwrap();
    assert!(disk_clean_zip.get("mimetype").is_some());
    assert!(disk_clean_zip.get("content.xml").is_some());
    assert!(disk_clean_zip.get("word/document.xml").is_none());

    let clean_key = session.version_doc_key().unwrap();
    let clean_versions = vstore.list_versions(&clean_key).unwrap();
    assert_eq!(clean_versions.len(), 1);
    assert_eq!(clean_versions[0].kind(), VersionKind::AutoSave);
    let clean_snap_bytes = vstore
        .load_version_bytes(&clean_key, clean_versions[0].version_id())
        .unwrap();
    assert!(clean_snap_bytes.starts_with(b"PK\x03\x04"));
    let clean_snap_zip =
        rocx_store::read_zip_bounded(&clean_snap_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(clean_snap_zip.get("word/document.xml").is_some());
    assert!(clean_snap_zip.get("mimetype").is_none());
    assert!(clean_snap_zip.get("content.xml").is_none());

    // Add an OMML equation so saving to a new .odt triggers lossy re-import sync.
    session
        .execute_command(crate::commands::CommandRequest::new(
            CommandId::new("insert.equation").unwrap(),
            serde_json::json!({ "linearText": "a+b=c" }),
        ))
        .unwrap();
    assert!(session.inspect_odt_save_loss().has_unsupported_formatting());

    let lossy_odt = root.join("lossy.odt");
    let lossy_out = session
        .save_to_path_with_format_detailed(&lossy_odt, FormatId::Odt, true)
        .unwrap();
    assert_eq!(lossy_out.stripped_categories, vec!["mathEquations"]);
    assert!(lossy_out.synced_from_odt);
    assert!(!lossy_out.synced_from_markdown);
    assert!(!session.inspect_odt_save_loss().has_unsupported_formatting());

    let lossy_key = session.version_doc_key().unwrap();
    assert_ne!(lossy_key, clean_key);
    let lossy_versions = vstore.list_versions(&lossy_key).unwrap();
    assert_eq!(lossy_versions.len(), 1);
    let lossy_snap_bytes = vstore
        .load_version_bytes(&lossy_key, lossy_versions[0].version_id())
        .unwrap();
    assert!(lossy_snap_bytes.starts_with(b"PK\x03\x04"));
    let lossy_snap_zip =
        rocx_store::read_zip_bounded(&lossy_snap_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(lossy_snap_zip.get("word/document.xml").is_some());
    assert!(lossy_snap_zip.get("mimetype").is_none());
    let (snap_pkg, _) =
        OoxmlPackage::from_bytes(&lossy_snap_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(
        !crate::session::inspect_odt_save_loss(&snap_pkg)
            .categories
            .is_empty(),
        "pre-reimport canonical .docx snapshot should preserve pre-strip OMML equation"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn m20_resolve_redaction_rects_matches_direct_no_markup_after_mode_switch() {
    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:xml="http://www.w3.org/XML/1998/namespace"><w:body><w:p><w:r><w:t xml:space="preserve">Prefix </w:t></w:r><w:del w:id="1" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:delText xml:space="preserve">DELETED_SPAN </w:delText></w:r></w:del><w:r><w:t>SECRET</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let blank_bytes = OoxmlPackage::new_blank().to_bytes().expect("blank bytes");
    let zip_map =
        rocx_store::read_zip_bounded(&blank_bytes, &ResourceLimits::DEFAULT).expect("zip");
    let xml_bytes = xml.into_bytes();
    let entries: Vec<(String, &[u8])> = zip_map
        .entries
        .iter()
        .map(|entry| {
            let bytes = if entry.raw_zip_name == "word/document.xml" {
                xml_bytes.as_slice()
            } else {
                entry.bytes.as_slice()
            };
            (entry.raw_zip_name.clone(), bytes)
        })
        .collect();
    let pkg_bytes = rocx_store::write_zip_deterministic(&entries).expect("rezip");
    let (pkg, _) =
        OoxmlPackage::from_bytes(&pkg_bytes, &ResourceLimits::DEFAULT).expect("parse pkg");
    let main_id = pkg.main_part_id().clone();

    let mut switched = EditorSession::from_package(pkg.clone(), None, SessionConfig::default())
        .expect("switched session");
    let para_id = switched.store().body().index().paragraphs()[0];
    switched.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    switched
        .add_redaction_mark(
            rocx_contracts::RedactionTarget::ParagraphRange {
                part_id: main_id.clone(),
                paragraph_id: para_id,
                utf16_start: 20,
                utf16_end: 26,
            },
            rocx_contracts::RedactionStyle::Black,
            None,
        )
        .expect("add mark in AllMarkup");
    switched.set_markup_mode(rocx_contracts::MarkupViewMode::NoMarkup);
    let switched_layout = switched.ensure_print_layout_arc().expect("switched layout");
    let switched_rects = super::resolve_redaction_rects_for_layout(
        &switched_layout,
        &main_id,
        switched.redaction_marks(),
    );

    let mut direct =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("direct");
    direct.set_markup_mode(rocx_contracts::MarkupViewMode::NoMarkup);
    direct
        .add_redaction_mark(
            rocx_contracts::RedactionTarget::ParagraphRange {
                part_id: main_id.clone(),
                paragraph_id: para_id,
                utf16_start: 7,
                utf16_end: 13,
            },
            rocx_contracts::RedactionStyle::Black,
            None,
        )
        .expect("add mark in NoMarkup");
    let direct_layout = direct.ensure_print_layout_arc().expect("direct layout");
    let direct_rects = super::resolve_redaction_rects_for_layout(
        &direct_layout,
        &main_id,
        direct.redaction_marks(),
    );

    assert!(!direct_rects.is_empty());
    assert_eq!(switched_rects, direct_rects);
}

#[test]
fn next_session_document_id_is_unique_bounded_and_allows_concurrent_recovery() {
    let mut seen = std::collections::HashSet::new();
    for _ in 0..32 {
        let id = super::next_session_document_id().expect("valid session document id");
        assert!(id.as_str().starts_with("session-"));
        assert!(id.as_str().len() <= rocx_recovery::limits::MAX_DOCUMENT_ID_LEN);
        assert!(
            id.as_str()
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        assert!(seen.insert(id.as_str().to_owned()));
    }

    let dir = std::env::temp_dir().join(format!(
        "rocx-new-window-recovery-{}",
        super::next_session_document_id().expect("id").as_str()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let store = rocx_recovery::RecoveryStore::with_defaults(dir.clone()).expect("store");
    let worker = rocx_recovery::RecoveryWorker::spawn(store).expect("worker");
    let cfg1 = SessionConfig {
        recovery: Some(worker.handle()),
        ..SessionConfig::default()
    };
    let cfg2 = SessionConfig {
        recovery: Some(worker.handle()),
        ..SessionConfig::default()
    };
    let s1 = EditorSession::new_blank(cfg1).expect("first session");
    let s2 = EditorSession::new_blank(cfg2).expect("second session");
    assert_ne!(s1.document_id(), s2.document_id());
    drop(s2);
    drop(s1);
    worker.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_policy_blocks_commands_and_emits_audit_events() {
    use std::sync::{Arc, Mutex};

    use rocx_contracts::CommandId;

    use crate::CommandRequest;
    use crate::error::CommandError;
    use crate::policy::{AuditEvent, AuditEventKind, AuditSink, SessionPolicy};

    struct RecordingSink(Mutex<Vec<AuditEvent>>);
    impl AuditSink for RecordingSink {
        fn record(&self, event: &AuditEvent) {
            self.0.lock().expect("lock sink").push(event.clone());
        }
    }

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let sink = Arc::new(RecordingSink(Mutex::new(Vec::new())));
    session.set_audit_sink(Some(Arc::clone(&sink) as Arc<dyn AuditSink>));

    let mut policy = SessionPolicy::default();
    policy
        .disabled_commands
        .insert("edit.insertText".to_owned());
    policy.disabled_export_formats.insert("PDF".to_owned());
    assert!(policy.is_restrictive());
    assert!(policy.is_export_format_blocked("pdf"));
    assert!(!policy.is_export_format_blocked("docx"));

    session.set_policy(policy);
    assert!(session.policy().is_command_blocked("EDIT.INSERTTEXT"));

    let insert_id = CommandId::new("edit.insertText").expect("valid command id");
    let state = session.can_execute(&insert_id);
    assert!(!state.enabled);
    assert_eq!(state.reason, "disabled by policy");

    let err = session
        .execute_command(CommandRequest::new(
            insert_id,
            serde_json::json!({ "text": "blocked" }),
        ))
        .expect_err("blocked command must fail");
    assert!(matches!(
        err,
        CommandError::Engine(rocx_contracts::EngineError::SecurityViolation(_))
    ));

    let recorded = sink.0.lock().expect("read sink");
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].kind, AuditEventKind::PolicyBlockedCommand);
    assert_eq!(recorded[0].detail, "edit.insertText");
    assert_eq!(recorded[0].document_id, session.document_id().as_str());
    drop(recorded);

    // Unblocked commands still execute normally.
    let bold_id = CommandId::new("text.bold").expect("valid command id");
    assert!(session.can_execute(&bold_id).enabled);
    session
        .execute_command(CommandRequest::new(bold_id, serde_json::Value::Null))
        .expect("unblocked command executes");
}

#[test]
fn set_sandbox_loader_replaces_session_loader() {
    use std::sync::Arc;

    use rocx_sandbox::SandboxedDocumentLoader;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let custom_loader = Arc::new(SandboxedDocumentLoader::with_worker_exe(PathBuf::from(
        "custom-sandbox-worker.exe",
    )));
    session.set_sandbox_loader(Arc::clone(&custom_loader));
    assert!(Arc::ptr_eq(session.sandbox_loader(), &custom_loader));
}

#[test]
fn open_bytes_with_policy_loads_builtin_formats_without_binding_source_path() {
    use rocx_contracts::CommandId;
    use rocx_sandbox::SandboxPolicy;

    use crate::CommandRequest;

    let mut source = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    source
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").expect("cmd"),
            serde_json::json!({ "text": "Android SAF payload" }),
        ))
        .expect("insert text");

    let docx_bytes = source
        .save_to_bytes(FormatId::Docx)
        .expect("save docx bytes");
    let md_bytes = source
        .save_to_bytes(FormatId::Markdown)
        .expect("save md bytes");
    let odt_bytes = source.save_to_bytes(FormatId::Odt).expect("save odt bytes");
    let txt_bytes = source
        .export_to_bytes(FormatId::PlainText)
        .expect("export txt bytes");

    let mut target = EditorSession::new_blank(SessionConfig::default()).expect("target session");

    // .docx detected via magic bytes with display_name preserved and no source_path.
    target
        .open_bytes(&docx_bytes, Some("contract.docx"), None)
        .expect("open docx bytes");
    assert!(target.lifecycle().source_path.is_none());
    assert_eq!(
        target.lifecycle().display_name.as_deref(),
        Some("contract.docx")
    );
    assert_eq!(target.lifecycle().opened_format, FormatId::Docx);
    assert!(!target.lifecycle().lossy_source);
    assert!(!target.lifecycle().dirty);
    assert!(target.requires_save_as());

    // .md resolved from display_name extension when extension_hint is omitted.
    target
        .open_bytes_with_policy(
            &md_bytes,
            Some("notes.md"),
            None,
            &SandboxPolicy::standard(),
        )
        .expect("open md bytes");
    assert!(target.lifecycle().source_path.is_none());
    assert_eq!(target.lifecycle().display_name.as_deref(), Some("notes.md"));
    assert_eq!(target.lifecycle().opened_format, FormatId::Markdown);
    assert!(!target.lifecycle().lossy_source);

    // .odt detected via magic bytes with explicit extension_hint.
    target
        .open_bytes_with_policy(&odt_bytes, None, Some("odt"), &SandboxPolicy::standard())
        .expect("open odt bytes");
    assert!(target.lifecycle().source_path.is_none());
    assert!(target.lifecycle().display_name.is_none());
    assert_eq!(target.lifecycle().opened_format, FormatId::Odt);
    assert!(!target.lifecycle().lossy_source);

    // .txt detected via extension_hint is marked lossy.
    target
        .open_bytes_with_policy(
            &txt_bytes,
            Some("readme"),
            Some(".txt"),
            &SandboxPolicy::standard(),
        )
        .expect("open txt bytes");
    assert!(target.lifecycle().source_path.is_none());
    assert_eq!(target.lifecycle().display_name.as_deref(), Some("readme"));
    assert_eq!(target.lifecycle().opened_format, FormatId::PlainText);
    assert!(target.lifecycle().lossy_source);
}

#[test]
fn open_bytes_with_policy_converts_dotx_and_supports_custom_format() {
    use std::sync::Arc;

    use rocx_io::{DocumentImporter, ImportResult, IoError};
    use rocx_sandbox::SandboxPolicy;

    struct CustomNoteImporter;
    impl DocumentImporter for CustomNoteImporter {
        fn format(&self) -> FormatId {
            FormatId::Custom(Arc::from("xnote"))
        }

        fn is_lossy(&self) -> bool {
            true
        }

        fn extensions(&self) -> &[&str] {
            &["xnote"]
        }

        fn import(&self, bytes: &[u8], _opts: &ImportOptions) -> Result<ImportResult, IoError> {
            let text =
                std::str::from_utf8(bytes).map_err(|e| IoError::InvalidInput(e.to_string()))?;
            let mut store = rocx_store::TreePackageStore::new(OoxmlPackage::new_blank());
            let p0 = store.body().index().paragraphs()[0];
            store
                .transact_story(
                    StoryScope::Body,
                    &[TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: text.to_owned(),
                    }],
                    TransactionOptions::default(),
                )
                .map_err(|e| IoError::InvalidInput(e.to_string()))?;
            Ok(ImportResult {
                package: store.package().clone(),
                format: self.format(),
                warnings: Vec::new(),
                lossy_source: true,
            })
        }
    }

    let dotx_bytes = OoxmlPackage::new_blank_template()
        .to_bytes()
        .expect("template bytes");
    let mut registry = FormatRegistry::with_builtin_codecs();
    registry.register_importer(Box::new(CustomNoteImporter));
    let mut target = EditorSession::new_blank(SessionConfig {
        format_registry: Some(Arc::new(registry)),
        ..SessionConfig::default()
    })
    .expect("target session");

    // .dotx template converts to untitled .docx document (clearing display_name).
    target
        .open_bytes_with_policy(
            &dotx_bytes,
            Some("Template.dotx"),
            None,
            &SandboxPolicy::standard(),
        )
        .expect("open dotx bytes");
    assert!(target.lifecycle().source_path.is_none());
    assert!(target.lifecycle().display_name.is_none());
    assert_eq!(target.lifecycle().opened_format, FormatId::Docx);
    assert!(!target.lifecycle().lossy_source);

    // Custom codec imports directly without worker spawn.
    target
        .open_bytes_with_policy(
            b"Custom note body",
            Some("memo.xnote"),
            None,
            &SandboxPolicy::standard(),
        )
        .expect("open custom bytes");
    assert!(target.lifecycle().source_path.is_none());
    assert_eq!(
        target.lifecycle().display_name.as_deref(),
        Some("memo.xnote")
    );
    assert_eq!(
        target.lifecycle().opened_format,
        FormatId::Custom(Arc::from("xnote"))
    );
    assert!(target.lifecycle().lossy_source);
}

#[test]
fn open_bytes_with_policy_rejects_oversized_and_unrecognized_payloads() {
    use rocx_contracts::EngineError;
    use rocx_sandbox::SandboxPolicy;

    use crate::error::CommandError;

    let mut bounded = EditorSession::new_blank(SessionConfig {
        resource_limits: ResourceLimits {
            max_package_bytes: 32,
            ..ResourceLimits::DEFAULT
        },
        ..SessionConfig::default()
    })
    .expect("bounded session");

    let oversized = vec![b'a'; 33];
    let size_err = bounded
        .open_bytes_with_policy(
            &oversized,
            Some("too_big.txt"),
            None,
            &SandboxPolicy::standard(),
        )
        .expect_err("oversized payload must fail");
    assert!(matches!(
        size_err,
        CommandError::Engine(EngineError::ResourceLimitExceeded(_))
    ));

    let bad_err = bounded
        .open_bytes_with_policy(
            b"\x00\x01\x02\x03",
            Some("mystery.bin"),
            None,
            &SandboxPolicy::standard(),
        )
        .expect_err("unrecognized format must fail");
    assert!(matches!(bad_err, CommandError::BadRequest(_)));
}

#[test]
fn save_to_bytes_clears_dirty_and_preserves_source_path() {
    use rocx_contracts::CommandId;

    use crate::CommandRequest;
    use crate::error::CommandError;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").expect("cmd"),
            serde_json::json!({ "text": "Byte save body" }),
        ))
        .expect("insert text");
    assert!(session.lifecycle().dirty);
    assert!(session.lifecycle().source_path.is_none());

    let docx_bytes = session
        .save_to_bytes(FormatId::Docx)
        .expect("save_to_bytes docx");
    assert!(docx_bytes.starts_with(b"PK\x03\x04"));
    assert!(!session.lifecycle().dirty);
    assert_eq!(
        session.lifecycle().saved_revision,
        session.store().revision()
    );
    assert!(session.lifecycle().source_path.is_none());

    // Non-editable format must be rejected.
    let non_editable = session
        .save_to_bytes(FormatId::Pdf)
        .expect_err("pdf is not editable for save_to_bytes");
    assert!(matches!(non_editable, CommandError::BadRequest(_)));

    // Lossy-sync save_to_bytes with equation clears dirty without setting source_path.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.equation").expect("cmd"),
            serde_json::json!({ "linearText": "x+y=z" }),
        ))
        .expect("insert equation");
    assert!(session.lifecycle().dirty);
    let odt_bytes = session
        .save_to_bytes(FormatId::Odt)
        .expect("save_to_bytes odt");
    assert!(odt_bytes.starts_with(b"PK\x03\x04"));
    assert!(!session.lifecycle().dirty);
    assert!(session.lifecycle().source_path.is_none());
}

#[test]
fn export_to_bytes_supports_formats_and_enforces_policy_with_audit_events() {
    use std::sync::{Arc, Mutex};

    use rocx_contracts::{CommandId, EngineError};

    use crate::CommandRequest;
    use crate::error::CommandError;
    use crate::policy::{AuditEvent, AuditEventKind, AuditSink, SessionPolicy};

    struct RecordingSink(Mutex<Vec<AuditEvent>>);
    impl AuditSink for RecordingSink {
        fn record(&self, event: &AuditEvent) {
            self.0.lock().expect("lock sink").push(event.clone());
        }
    }

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").expect("cmd"),
            serde_json::json!({ "text": "Export byte stream test" }),
        ))
        .expect("insert text");
    assert!(session.lifecycle().dirty);

    let pdf_bytes = session
        .export_to_bytes(FormatId::Pdf)
        .expect("export pdf bytes");
    assert!(pdf_bytes.starts_with(b"%PDF-"));

    let docx_bytes = session
        .export_to_bytes(FormatId::Docx)
        .expect("export docx bytes");
    assert!(docx_bytes.starts_with(b"PK\x03\x04"));

    let md_bytes = session
        .export_to_bytes(FormatId::Markdown)
        .expect("export md bytes");
    assert!(
        std::str::from_utf8(&md_bytes)
            .expect("utf8 md")
            .contains("Export byte stream test")
    );

    let html_bytes = session
        .export_to_bytes(FormatId::Html)
        .expect("export html bytes");
    assert!(
        std::str::from_utf8(&html_bytes)
            .expect("utf8 html")
            .contains("Export byte stream test")
    );
    // Non-destructive export keeps dirty state unchanged.
    assert!(session.lifecycle().dirty);

    let sink = Arc::new(RecordingSink(Mutex::new(Vec::new())));
    session.set_audit_sink(Some(Arc::clone(&sink) as Arc<dyn AuditSink>));
    let mut policy = SessionPolicy {
        require_audit_logging: true,
        ..SessionPolicy::default()
    };
    policy.disabled_export_formats.insert("PDF".to_owned());
    session.set_policy(policy);

    let blocked = session
        .export_to_bytes(FormatId::Pdf)
        .expect_err("policy must block pdf export");
    assert!(matches!(
        blocked,
        CommandError::Engine(EngineError::SecurityViolation(_))
    ));

    let _ = session
        .export_to_bytes(FormatId::Html)
        .expect("unblocked html export succeeds");

    let events = sink.0.lock().expect("read sink");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].kind, AuditEventKind::PolicyBlockedCommand);
    assert_eq!(events[0].detail, "pdf");
    assert_eq!(events[0].document_id, session.document_id().as_str());
    assert_eq!(events[1].kind, AuditEventKind::DocumentExported);
    assert_eq!(events[1].detail, "html");
    assert_eq!(events[1].document_id, session.document_id().as_str());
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
    assert!(super::inspect_save_loss_categories(&FormatId::Docx, session.package()).is_empty());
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
