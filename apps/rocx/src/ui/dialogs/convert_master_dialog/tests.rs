use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::RenderImage;
use rocx_commands::{EditorSession, MasterFolderLayout, SessionConfig, SplitStrategy};
use rocx_contracts::ResourceLimits;
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_i18n::{Locale, catalog};
use rocx_layout::{BlockBox, DocumentLayout, SectionColumnBox};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    MAX_MASTER_SUBDOCS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlNode, OoxmlPackage,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, TemplateUpdateOutcome, WML_NS,
    write_zip_deterministic,
};

use super::{
    ConvertToMasterDialogState, ConvertToMasterPromptDialogState, PageThumbnailCache,
    PreviewViewMode, evaluate_master_conversion_offer,
};
use crate::feature_groups::FeatureGroup;
use crate::profile::{ProfilePaths, ProfilePathsDesktopExt as _};
use crate::state::{ActiveDialog, DocumentWindowState};

fn dummy_render_image(seed: u8) -> Arc<RenderImage> {
    let mut rgba = image::RgbaImage::new(2, 2);
    for pixel in rgba.pixels_mut() {
        *pixel = image::Rgba([seed, seed, seed, 255]);
    }
    let frame = image::Frame::new(rgba);
    let ri = RenderImage::new(vec![frame]);
    Arc::new(ri)
}

fn build_heading_pkg(h1_count: usize, paras_per_section: usize) -> OoxmlPackage {
    let mut body = String::new();
    body.push_str("<w:p><w:r><w:t>Preamble Intro</w:t></w:r></w:p>");
    for c in 1..=h1_count {
        body.push_str(&format!(
                r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter {c}</w:t></w:r></w:p>"#
            ));
        for p in 1..=paras_per_section {
            body.push_str(&format!(
                "<w:p><w:r><w:t>Chapter {c} paragraph {p}</w:t></w:r></w:p>"
            ));
        }
    }
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
                <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
            </w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body>{body}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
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
    .unwrap();
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

fn build_layout_for_pkg(
    pkg: &OoxmlPackage,
    continuation_page_idx: Option<usize>,
) -> DocumentLayout {
    let mut sess = EditorSession::from_package(
        pkg.clone(),
        None,
        SessionConfig {
            discovery_mode: DiscoveryMode::BundledOnly,
            ..SessionConfig::default()
        },
    )
    .unwrap();
    let base_layout = sess.ensure_layout().unwrap().clone();
    let base_page = (*base_layout.pages[0]).clone();
    let base_para = match &base_page.columns[0].blocks[0] {
        BlockBox::Paragraph(p) => (**p).clone(),
        _ => panic!("expected paragraph box"),
    };
    let part_id = pkg.main_part_id().clone();
    let body = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .unwrap();
    let block_ids: Vec<_> = body
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| !e.is_wml("sectPr"))
        .map(|e| e.id)
        .collect();

    // Map one movable block per page, optionally inserting a continuation page sharing the previous block.
    let mut pages = Vec::new();
    for (idx, &id) in block_ids.iter().enumerate() {
        let mut pb = base_para.clone();
        pb.part_id = part_id.clone();
        pb.paragraph_id = id;
        let mut col = SectionColumnBox {
            rect: base_page.columns[0].rect,
            blocks: vec![BlockBox::Paragraph(Arc::new(pb.clone()))].into(),
            column_index: 0,
        };
        let mut pg = base_page.clone();
        pg.page_index = pages.len();
        pg.display_page_number = (pages.len() + 1) as u32;
        pg.columns = vec![col.clone()].into();
        pages.push(Arc::new(pg));

        if continuation_page_idx == Some(idx) {
            col.blocks = vec![BlockBox::Paragraph(Arc::new(pb))].into();
            let mut cont_pg = base_page.clone();
            cont_pg.page_index = pages.len();
            cont_pg.display_page_number = (pages.len() + 1) as u32;
            cont_pg.columns = vec![col].into();
            pages.push(Arc::new(cont_pg));
        }
    }
    let mut layout = base_layout;
    layout.pages = pages.into();
    layout
}

#[test]
fn prompt_dialog_state_formats_messages_and_persists_suppression() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rocx-cm-prompt-test-{nanos}"));
    let profile = ProfilePaths::from_root(&dir);
    let mut settings = profile.ensure_initialized().unwrap();

    let cat = catalog(Locale::En);
    let mut st = ConvertToMasterPromptDialogState {
        page_count: 42,
        chapter_count: 5,
        has_toc_or_index: false,
        dont_ask_again: false,
    };
    let msg = st.message(cat);
    assert!(msg.contains("42") && msg.contains('5'));
    assert!(!msg.contains("Table of Contents"));

    st.has_toc_or_index = true;
    let msg_toc = st.message(cat);
    assert!(msg_toc.contains("42") && msg_toc.contains('5'));
    assert!(msg_toc.contains("Table of Contents"));

    // Unchecked -> does not suppress.
    st.persist_suppression_if_checked(&mut settings, &profile)
        .unwrap();
    assert!(!settings.suppress_master_doc_conversion_prompt);

    // Checked -> sets and saves suppression.
    st.dont_ask_again = true;
    st.persist_suppression_if_checked(&mut settings, &profile)
        .unwrap();
    assert!(settings.suppress_master_doc_conversion_prompt);
    let reloaded = profile.ensure_initialized().unwrap();
    assert!(reloaded.suppress_master_doc_conversion_prompt);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn thumbnail_lru_eviction_and_clear_route_textures_to_pending_gpu_drops() {
    let mut cache = PageThumbnailCache::with_capacity(2);
    let mut drops = Vec::new();
    cache.insert(0, Some(dummy_render_image(1)), &mut drops);
    cache.insert(1, Some(dummy_render_image(2)), &mut drops);
    assert!(drops.is_empty());
    assert_eq!(cache.len(), 2);

    // Touch page 0 so page 1 becomes LRU.
    assert!(cache.get_and_touch(0).is_some());
    cache.insert(2, Some(dummy_render_image(3)), &mut drops);
    assert_eq!(cache.len(), 2);
    assert_eq!(drops.len(), 1);
    assert!(cache.peek(1).is_none());
    assert!(cache.peek(0).is_some());
    assert!(cache.peek(2).is_some());

    // Replacing an existing key drops the old texture.
    cache.insert(0, Some(dummy_render_image(4)), &mut drops);
    assert_eq!(drops.len(), 2);

    // Clear drops remaining textures and increments generation.
    let gen_before = cache.generation;
    cache.clear(&mut drops);
    assert_eq!(cache.len(), 0);
    assert_eq!(drops.len(), 4);
    assert_eq!(cache.generation, gen_before + 1);
}

#[test]
fn dialog_state_handles_presets_toggles_shifts_continuation_and_cap() {
    let pkg = Arc::new(build_heading_pkg(3, 2));
    let layout = Arc::new(build_layout_for_pkg(&pkg, Some(1)));
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let src = PathBuf::from("docs").join("Book.docx");
    let cat = catalog(Locale::En);

    let mut st = ConvertToMasterDialogState::from_parts(
        Arc::clone(&pkg),
        Some(Arc::clone(&layout)),
        Arc::clone(&fonts),
        Some(src),
        false,
        false,
    );
    assert_eq!(st.strategy, SplitStrategy::Heading1);
    assert_eq!(st.splits.len(), 3);
    assert!(st.keep_preamble);
    assert!(st.front_matter_page_range().is_some());
    assert_eq!(st.master_filename, "Book_master.docx");
    assert_eq!(st.view_mode, PreviewViewMode::AllPages);

    // Continuation page at index 2 (inserted right after block 1) must reject split toggle.
    let cont_page_idx = st
        .page_infos
        .iter()
        .position(|p| p.is_continuation_only)
        .expect("continuation page");
    assert!(st.toggle_split_at_page(cont_page_idx, cat).is_err());

    // Valid non-continuation page toggles split on and off.
    let valid_page = st
        .page_infos
        .iter()
        .position(|p| {
            !p.is_continuation_only
                && p.first_new_block_idx.is_some()
                && st.split_index_for_page(p.page_index).is_none()
        })
        .expect("non-split valid page");
    assert_eq!(st.toggle_split_at_page(valid_page, cat), Ok(true));
    assert_eq!(st.strategy, SplitStrategy::Custom);
    assert_eq!(st.splits.len(), 4);
    assert_eq!(st.toggle_split_at_page(valid_page, cat), Ok(false));
    assert_eq!(st.splits.len(), 3);

    // Shift first split backward onto page 0 (preamble) and forward back.
    assert!(st.can_shift_split(0, -1));
    assert!(st.shift_split_by_pages(0, -1));
    assert_eq!(st.splits[0].start_block_idx, 0);
    assert!(st.shift_split_by_pages(0, 1));
    assert_eq!(st.splits[0].start_block_idx, 1);

    // Reset to suggested restores recommended splits and strategy.
    st.select_strategy(SplitStrategy::PageInterval(4));
    assert_eq!(st.strategy, SplitStrategy::PageInterval(4));
    st.reset_to_suggested();
    assert_eq!(st.strategy, SplitStrategy::Heading1);
    assert_eq!(st.splits.len(), 3);

    // Layout-None fallback must initialize cleanly without panicking.
    let no_layout = ConvertToMasterDialogState::from_parts(pkg, None, fonts, None, false, false);
    assert_eq!(no_layout.splits.len(), 3);
    assert!(no_layout.page_infos.is_empty());
    assert_eq!(no_layout.master_filename, "MasterDocument.docx");
}

#[test]
fn dialog_state_enforces_64_cap_validation_collision_and_folder_layouts() {
    let pkg = Arc::new(build_heading_pkg(65, 1));
    let layout = Arc::new(build_layout_for_pkg(&pkg, None));
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let cat = catalog(Locale::En);

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rocx-cm-validate-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let source_path = dir.join("Thesis.docx");
    std::fs::write(&source_path, b"placeholder").unwrap();

    let mut st = ConvertToMasterDialogState::from_parts(
        pkg,
        Some(layout),
        fonts,
        Some(source_path.clone()),
        false,
        false,
    );
    // Large doc (>64 pages) defaults to SplitBoundaries and thins to 64.
    assert_eq!(st.view_mode, PreviewViewMode::SplitBoundaries);
    assert_eq!(st.splits.len(), MAX_MASTER_SUBDOCS);

    // Trying to add a 65th split is rejected cleanly.
    let non_split_page = st
        .page_infos
        .iter()
        .position(|p| !p.is_continuation_only && st.split_index_for_page(p.page_index).is_none())
        .expect("extra page");
    let cap_err = st.toggle_split_at_page(non_split_page, cat).unwrap_err();
    assert!(cap_err.contains("64"));

    // Folder layout switching updates planned paths live.
    st.set_folder_layout(MasterFolderLayout::SameFolder);
    let p_same = st.planned_paths.as_ref().unwrap();
    assert_eq!(p_same.master_dir, dir);
    assert_eq!(p_same.subdoc_dir, dir);

    st.set_folder_layout(MasterFolderLayout::AllInSubfolder);
    let p_all = st.planned_paths.as_ref().unwrap();
    assert_eq!(p_all.master_dir, dir.join("master_document"));
    assert_eq!(p_all.subdoc_dir, dir.join("master_document"));

    // Source file collision must be rejected even if overwrite_existing is true.
    st.set_folder_layout(MasterFolderLayout::SameFolder);
    st.master_filename = "Thesis.docx".to_owned();
    st.overwrite_existing = true;
    assert_eq!(
        st.validate(cat),
        Err(cat.translate("dialogs.convertMaster.errorOriginalCollision"))
    );

    // Existing target file is rejected when overwrite_existing is false, allowed when true.
    st.master_filename = "Thesis_master.docx".to_owned();
    std::fs::write(dir.join("Thesis_master.docx"), b"existing").unwrap();
    st.overwrite_existing = false;
    assert_eq!(
        st.validate(cat),
        Err(cat.translate("dialogs.convertMaster.errorExists"))
    );
    st.overwrite_existing = true;
    assert!(st.validate(cat).is_ok());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn post_load_offer_evaluates_once_and_respects_template_and_suppression_guards() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rocx-cm-offer-{nanos}"));
    let profile = ProfilePaths::from_root(&dir);
    let settings = profile.ensure_initialized().unwrap();

    let pkg = build_heading_pkg(4, 200);
    let session = EditorSession::from_package(
        pkg,
        Some(dir.join("BigReport.docx")),
        SessionConfig {
            discovery_mode: DiscoveryMode::BundledOnly,
            ..SessionConfig::default()
        },
    )
    .unwrap();

    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state.chrome.start_screen.visible = false;
    state.chrome.active_dialog = ActiveDialog::None;

    // First evaluation evaluates and marks last_master_offer_evaluated_doc_id.
    let doc_id = state.session.document_id().clone();
    let first = evaluate_master_conversion_offer(&mut state);
    assert!(first.is_some());
    assert_eq!(state.last_master_offer_evaluated_doc_id, Some(doc_id));

    // Second evaluation for same document returns None (evaluated at most once).
    assert!(evaluate_master_conversion_offer(&mut state).is_none());

    // Resetting evaluated doc id with suppression enabled returns None.
    state.last_master_offer_evaluated_doc_id = None;
    state.settings.suppress_master_doc_conversion_prompt = true;
    assert!(evaluate_master_conversion_offer(&mut state).is_none());

    // Resetting with LargeDocuments disabled returns None.
    state.last_master_offer_evaluated_doc_id = None;
    state.settings.suppress_master_doc_conversion_prompt = false;
    state
        .chrome
        .feature_visibility
        .set_enabled(FeatureGroup::LargeDocuments, false);
    assert!(evaluate_master_conversion_offer(&mut state).is_none());

    // .dotx template path is never offered conversion.
    state
        .chrome
        .feature_visibility
        .set_enabled(FeatureGroup::LargeDocuments, true);
    let tpl_pkg = build_heading_pkg(4, 200);
    let tpl_session = EditorSession::from_package(
        tpl_pkg,
        Some(dir.join("Template.dotx")),
        SessionConfig {
            discovery_mode: DiscoveryMode::BundledOnly,
            ..SessionConfig::default()
        },
    )
    .unwrap();
    let mut tpl_state = DocumentWindowState::from_startup(
        tpl_session,
        ProfilePaths::from_root(&dir),
        crate::profile::DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    tpl_state.chrome.start_screen.visible = false;
    tpl_state.chrome.active_dialog = ActiveDialog::None;
    assert!(evaluate_master_conversion_offer(&mut tpl_state).is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn execute_master_conversion_snapshot_writes_copy_without_modifying_source() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rocx-cm-exec-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let source_path = dir.join("Original.docx");
    let pkg = build_heading_pkg(2, 2);
    let orig_bytes = pkg.to_bytes().unwrap();
    std::fs::write(&source_path, &orig_bytes).unwrap();

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let st = ConvertToMasterDialogState::from_parts(
        Arc::new(pkg.clone()),
        None,
        Arc::clone(&fonts),
        Some(source_path.clone()),
        false,
        false,
    );
    let sandbox = rocx_commands::PathSandbox::unrestricted();
    let (master_path, subdoc_count) = super::execute_master_conversion_snapshot(
        &pkg,
        Some(source_path.clone()),
        fonts,
        sandbox,
        st.to_command_params(),
    )
    .expect("conversion succeeds");

    assert_eq!(subdoc_count, 2);
    assert!(master_path.is_file());
    assert_eq!(std::fs::read(&source_path).unwrap(), orig_bytes);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn selected_boundary_pages_and_thumbnails_do_not_underflow_on_page_zero() {
    let pkg = Arc::new(build_heading_pkg(2, 1));
    let layout = Arc::new(build_layout_for_pkg(&pkg, None));
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));

    let mut st = ConvertToMasterDialogState::from_parts(
        pkg,
        Some(layout),
        fonts,
        Some(PathBuf::from("docs").join("Single.docx")),
        false,
        false,
    );
    st.splits[0].page_index = 0;
    st.selected_split_index = Some(0);

    assert_eq!(st.selected_boundary_pages(), Some((None, 0)));
    assert!(st.wanted_thumbnail_pages().contains(&0));
}
