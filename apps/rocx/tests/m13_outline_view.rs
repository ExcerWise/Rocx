#![forbid(unsafe_code)]

//! Milestone 13 Task 4 tests for Outline View projection and filtering.

use rocx::ui::outline_view::{OutlineViewState, build_outline_rows, build_outline_rows_localized};
use rocx_contracts::ResourceLimits;
use rocx_i18n::{Locale, catalog};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

fn build_pkg(body_xml: &str) -> OoxmlPackage {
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
            <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style>
            <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:b/><w:sz w:val="26"/></w:rPr></w:style>
            <w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:pPr><w:outlineLvl w:val="2"/></w:pPr></w:style>
        </w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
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
    .expect("write zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

#[test]
fn outline_view_filters_collapsed_subtrees_and_show_level_deterministically() {
    let pkg = build_pkg(
        r#"
        <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter One</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Section 1.1</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading3"/></w:pPr><w:r><w:t>Subsection 1.1.1</w:t></w:r></w:p>
        <w:p><w:r><w:t>First line</w:t><w:br/><w:t>Second line that must not mutate XML</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter Two</w:t></w:r></w:p>
        <w:p><w:r><w:t>Body Two</w:t></w:r></w:p>
        "#,
    );
    let pkg_before = pkg.clone();
    let body = pkg.main_part().root.children[0].as_element().expect("body");
    let h1_one_id = body.children[0].as_element().unwrap().id;

    // Default state shows all rows.
    let mut state = OutlineViewState::default();
    let all_rows = build_outline_rows(&pkg, &state);
    assert_eq!(all_rows.len(), 6);
    assert_eq!(all_rows[0].level, Some(1));
    assert_eq!(all_rows[1].level, Some(2));
    assert_eq!(all_rows[2].level, Some(3));
    assert_eq!(all_rows[3].level, None);
    assert_eq!(all_rows[4].level, Some(1));
    assert_eq!(all_rows[5].level, None);

    // Collapsing Chapter One hides Section 1.1, Subsection 1.1.1, and its body paragraph while keeping Chapter Two visible.
    state.collapsed_headings.insert(h1_one_id);
    let collapsed_rows = build_outline_rows(&pkg, &state);
    let collapsed_titles: Vec<&str> = collapsed_rows.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(
        collapsed_titles,
        vec!["Chapter One", "Chapter Two", "Body Two"]
    );
    assert!(collapsed_rows[0].is_collapsed);
    assert!(collapsed_rows[0].has_children);

    // Uncollapse and filter by show_level = Some(2): hides level 3+ and body text.
    state.collapsed_headings.clear();
    state.show_level = Some(2);
    let level2_rows = build_outline_rows(&pkg, &state);
    let level2_titles: Vec<&str> = level2_rows.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(
        level2_titles,
        vec!["Chapter One", "Section 1.1", "Chapter Two"]
    );

    // show_first_line_only truncates multi-line body display without mutating document XML.
    state.show_level = None;
    state.show_first_line_only = true;
    let first_line_rows = build_outline_rows(&pkg, &state);
    assert!(first_line_rows[3].is_truncated);
    assert!(first_line_rows[3].text.starts_with("First line"));
    assert!(!first_line_rows[3].text.contains("Second line"));
    assert_eq!(pkg, pkg_before);
}

#[test]
fn outline_view_slot_routing_and_previous_view_restore_roundtrip() {
    use gpui_kit::assets::IconName;
    use rocx::chrome_router::{ChromeActivationResult, HostChromeRouter, NoopChromeCallbacks};
    use rocx::profile::{DesktopSettings, ProfilePaths};
    use rocx::state::DocumentWindowState;
    use rocx::ui::slot_widgets::slot_icon;
    use rocx_commands::{EditorSession, SessionConfig};
    use rocx_contracts::DocumentViewMode;
    use rocx_store::TemplateUpdateOutcome;

    let pkg = build_pkg(
        r#"
        <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>H1</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>H2</w:t></w:r></w:p>
        "#,
    );
    let session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let root = std::env::temp_dir().join(format!("rocx-outline-it-{}", std::process::id()));
    let profile = ProfilePaths::from_root(root);
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut callbacks = NoopChromeCallbacks;

    // Switch Draft -> Outline; previous_non_outline_view must remember Draft.
    let res_draft =
        HostChromeRouter::activate_slot(&mut state, "view.draftView", None, &mut callbacks);
    assert!(matches!(res_draft, ChromeActivationResult::Executed { .. }));
    state.sync_chrome_from_session();
    assert_eq!(state.chrome.view_mode, DocumentViewMode::Draft);

    let res_outline =
        HostChromeRouter::activate_slot(&mut state, "view.outlineView", None, &mut callbacks);
    assert!(matches!(
        res_outline,
        ChromeActivationResult::Executed { .. }
    ));
    state.sync_chrome_from_session();
    assert_eq!(state.chrome.view_mode, DocumentViewMode::Outline);
    assert_eq!(
        state.chrome.previous_non_outline_view,
        DocumentViewMode::Draft
    );

    assert_eq!(slot_icon("outline.promote"), IconName::ArrowLeft);
    assert_eq!(slot_icon("outline.demote"), IconName::ArrowRight);
    assert_eq!(slot_icon("outline.demoteToBody"), IconName::ChevronsRight);
    assert_eq!(slot_icon("outline.moveUp"), IconName::ArrowUp);
    assert_eq!(slot_icon("outline.moveDown"), IconName::ArrowDown);
}

#[test]
fn outline_view_formats_table_rows_using_localized_catalog() {
    let pkg = build_pkg(
        r#"
        <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>H1</w:t></w:r></w:p>
        <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
        "#,
    );
    let state = OutlineViewState::default();
    let en_rows = build_outline_rows(&pkg, &state);
    assert_eq!(en_rows[1].text, "Table (1×1)");

    let de_rows = build_outline_rows_localized(&pkg, &state, Locale::De);
    let expected_de = catalog(Locale::De)
        .format("outline.tableRow", &[("rows", "1"), ("cols", "1")])
        .expect("de format");
    assert_eq!(de_rows[1].text, expected_de);
}
