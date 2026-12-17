use std::path::Path;
use std::sync::Arc;

use rocx_contracts::{NodeId, PartId, ResourceLimits};
use rocx_layout::{BlockBox, DocumentLayout, PageLayout, ParagraphBox, SectionColumnBox, TableBox};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlNode, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

use super::{
    MasterFolderLayout, SplitStrategy, assess_document_for_master_conversion,
    assess_document_for_master_conversion_opt, build_page_block_index, compute_splits_for_strategy,
    compute_splits_for_strategy_opt, derive_master_conversion_paths,
    derive_master_conversion_paths_with_overrides,
};
use crate::commands::outline::{body_movable_len, find_body_element};
use crate::error::CommandError;

fn build_pkg(body_xml: &str, extra_styles_xml: &str) -> OoxmlPackage {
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
                <w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="2"/></w:pPr></w:style>
                <w:style w:type="paragraph" w:styleId="Appendix1"><w:name w:val="Appendix 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
                {extra_styles_xml}
            </w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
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

fn body_block_ids(pkg: &OoxmlPackage) -> Vec<NodeId> {
    let body = find_body_element(pkg).expect("body");
    let len = body_movable_len(body);
    body.children[..len]
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.id)
        .collect()
}

fn base_layout_template() -> (Arc<DocumentLayout>, PageLayout, ParagraphBox) {
    let mut sess =
        crate::session::EditorSession::new_blank(crate::session::SessionConfig::default())
            .expect("blank session");
    let layout = sess.ensure_layout_arc().expect("blank layout");
    let base_page = (*layout.pages[0]).clone();
    let base_para = match &base_page.columns[0].blocks[0] {
        BlockBox::Paragraph(p) => (**p).clone(),
        _ => panic!("expected paragraph box in blank layout"),
    };
    (layout, base_page, base_para)
}

fn make_para_box(base: &ParagraphBox, part_id: &PartId, paragraph_id: NodeId) -> BlockBox {
    let mut pb = base.clone();
    pb.part_id = part_id.clone();
    pb.paragraph_id = paragraph_id;
    pb.rect = kurbo::Rect::new(0.0, 0.0, 400.0, 20.0);
    BlockBox::Paragraph(Arc::new(pb))
}

fn make_table_box(part_id: &PartId, node_id: NodeId) -> BlockBox {
    BlockBox::Table(Arc::new(TableBox {
        node_id,
        part_id: part_id.clone(),
        rect: kurbo::Rect::new(0.0, 0.0, 400.0, 100.0),
        rows: Arc::from([]),
        borders: Arc::from([]),
        shadings: Arc::from([]),
        caption: None,
        description: None,
    }))
}

fn make_layout_from_page_blocks(
    base_doc: &DocumentLayout,
    base_page: &PageLayout,
    pages_blocks: Vec<Vec<BlockBox>>,
) -> DocumentLayout {
    let mut layout = base_doc.clone();
    let pages: Vec<Arc<PageLayout>> = pages_blocks
        .into_iter()
        .enumerate()
        .map(|(idx, blocks)| {
            let mut page = base_page.clone();
            page.page_index = idx;
            page.display_page_number = (idx + 1) as u32;
            page.formatted_page_number = Arc::from((idx + 1).to_string());
            page.columns = Arc::from([SectionColumnBox {
                column_index: 0,
                rect: kurbo::Rect::new(0.0, 0.0, 400.0, 600.0),
                blocks: Arc::from(blocks),
            }]);
            Arc::new(page)
        })
        .collect();
    layout.pages = Arc::from(pages);
    layout
}

#[test]
fn page_block_index_detects_continuation_pages_and_headings() {
    let (base_doc, base_page, base_para) = base_layout_template();
    let body_xml = r#"
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter One</w:t></w:r></w:p>
            <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
            <w:p><w:r><w:t>After table</w:t></w:r></w:p>
        "#;
    let pkg = build_pkg(body_xml, "");
    let ids = body_block_ids(&pkg);
    let main_id = pkg.main_part_id();
    // Page 0: Heading1 + Table start
    // Page 1: Table continuation only
    // Page 2: Table continuation + Paragraph 2 start
    let layout = make_layout_from_page_blocks(
        &base_doc,
        &base_page,
        vec![
            vec![
                make_para_box(&base_para, main_id, ids[0]),
                make_table_box(main_id, ids[1]),
            ],
            vec![make_table_box(main_id, ids[1])],
            vec![
                make_table_box(main_id, ids[1]),
                make_para_box(&base_para, main_id, ids[2]),
            ],
        ],
    );

    let info = build_page_block_index(&pkg, &layout);
    assert_eq!(info.len(), 3);
    assert_eq!(info[0].first_new_block_idx, Some(0));
    assert!(!info[0].is_continuation_only);
    assert_eq!(info[0].heading_title.as_deref(), Some("Chapter One"));
    assert_eq!(info[0].heading_level, Some(1));

    assert_eq!(info[1].first_new_block_idx, None);
    assert!(info[1].is_continuation_only);
    assert_eq!(info[1].heading_title, None);

    assert_eq!(info[2].first_new_block_idx, Some(2));
    assert!(!info[2].is_continuation_only);
    assert_eq!(info[2].heading_title, None);
}

#[test]
fn assessment_thresholds_cover_small_unstructured_and_structured_docs() {
    let (base_doc, base_page, base_para) = base_layout_template();
    // 1. Small structured doc (5 pages, 3 headings) -> should_offer = false
    let mut xml = String::new();
    for i in 1..=5 {
        xml.push_str(&format!(
                r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter {i}</w:t></w:r></w:p>"#
            ));
    }
    let pkg = build_pkg(&xml, "");
    let ids = body_block_ids(&pkg);
    let main_id = pkg.main_part_id();
    let small_layout = make_layout_from_page_blocks(
        &base_doc,
        &base_page,
        ids.iter()
            .map(|&id| vec![make_para_box(&base_para, main_id, id)])
            .collect(),
    );
    let small_assess = assess_document_for_master_conversion(&pkg, &small_layout);
    assert!(!small_assess.should_offer);
    assert_eq!(small_assess.heading_counts, [5, 0, 0]);
    assert_eq!(small_assess.recommended_strategy, SplitStrategy::Heading1);

    // 2. Unstructured doc (12 pages, no headings -> PageInterval(15) yields 1 split, no TOC/Index -> false)
    let mut plain_xml = String::new();
    for i in 1..=25 {
        plain_xml.push_str(&format!(r#"<w:p><w:r><w:t>Line {i}</w:t></w:r></w:p>"#));
    }
    let plain_pkg = build_pkg(&plain_xml, "");
    let plain_ids = body_block_ids(&plain_pkg);
    let plain_main = plain_pkg.main_part_id();
    let small_plain_layout = make_layout_from_page_blocks(
        &base_doc,
        &base_page,
        plain_ids[..12]
            .iter()
            .map(|&id| vec![make_para_box(&base_para, plain_main, id)])
            .collect(),
    );
    let plain_assess = assess_document_for_master_conversion(&plain_pkg, &small_plain_layout);
    assert!(!plain_assess.should_offer);
    assert_eq!(
        plain_assess.recommended_strategy,
        SplitStrategy::PageInterval(15)
    );
    assert_eq!(plain_assess.suggested_splits.len(), 1);

    // 3. >= 20 pages structured with Appendix1 (outlineLvl 0 -> H1) -> should_offer = true, keep_preamble_default = true
    let mut structured_xml = r#"<w:p><w:r><w:t>Cover</w:t></w:r></w:p>"#.to_owned();
    for i in 1..=19 {
        let style = if i == 19 { "Appendix1" } else { "Heading1" };
        structured_xml.push_str(&format!(
            r#"<w:p><w:pPr><w:pStyle w:val="{style}"/></w:pPr><w:r><w:t>Part {i}</w:t></w:r></w:p>"#
        ));
    }
    let s_pkg = build_pkg(&structured_xml, "");
    let s_ids = body_block_ids(&s_pkg);
    let s_main = s_pkg.main_part_id();
    let s_layout = make_layout_from_page_blocks(
        &base_doc,
        &base_page,
        s_ids
            .iter()
            .map(|&id| vec![make_para_box(&base_para, s_main, id)])
            .collect(),
    );
    let s_assess = assess_document_for_master_conversion(&s_pkg, &s_layout);
    assert!(s_assess.should_offer);
    assert_eq!(s_assess.heading_counts[0], 19);
    assert!(s_assess.keep_preamble_default);
    assert_eq!(s_assess.suggested_splits[0].start_block_idx, 1);
}

#[test]
fn assessment_thresholds_cover_toc_sections_index_and_already_master_docs() {
    let (base_doc, base_page, base_para) = base_layout_template();
    // 1. 12 pages with 3 headings + TOC SDT -> should_offer = true
    let mut toc_xml = r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr><w:sdtContent><w:p><w:r><w:t>TOC</w:t></w:r></w:p></w:sdtContent></w:sdt>"#.to_owned();
    for i in 1..=11 {
        if i <= 3 {
            toc_xml.push_str(&format!(
                    r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Sec {i}</w:t></w:r></w:p>"#
                ));
        } else {
            toc_xml.push_str(&format!(r#"<w:p><w:r><w:t>Body {i}</w:t></w:r></w:p>"#));
        }
    }
    let toc_pkg = build_pkg(&toc_xml, "");
    let toc_ids = body_block_ids(&toc_pkg);
    let toc_main = toc_pkg.main_part_id();
    let toc_layout = make_layout_from_page_blocks(
        &base_doc,
        &base_page,
        toc_ids
            .iter()
            .map(|&id| vec![make_para_box(&base_para, toc_main, id)])
            .collect(),
    );
    let toc_assess = assess_document_for_master_conversion(&toc_pkg, &toc_layout);
    assert!(toc_assess.has_toc);
    assert!(toc_assess.should_offer);

    // 2. 12 pages with 3 sections (no headings, no TOC, no Index) -> should_offer = false
    let mut sec_xml = String::new();
    for i in 1..=12 {
        if matches!(i, 4 | 8) {
            sec_xml.push_str(
                    r#"<w:p><w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:pPr><w:r><w:t>Break</w:t></w:r></w:p>"#,
                );
        } else {
            sec_xml.push_str(&format!(r#"<w:p><w:r><w:t>Body {i}</w:t></w:r></w:p>"#));
        }
    }
    let sec_pkg = build_pkg(&sec_xml, "");
    let sec_ids = body_block_ids(&sec_pkg);
    let sec_main = sec_pkg.main_part_id();
    let sec_layout = make_layout_from_page_blocks(
        &base_doc,
        &base_page,
        sec_ids
            .iter()
            .map(|&id| vec![make_para_box(&base_para, sec_main, id)])
            .collect(),
    );
    let sec_assess = assess_document_for_master_conversion(&sec_pkg, &sec_layout);
    assert_eq!(sec_assess.recommended_strategy, SplitStrategy::Sections);
    assert_eq!(sec_assess.section_count, 3);
    assert!(!sec_assess.has_toc);
    assert!(!sec_assess.has_index);
    assert!(!sec_assess.should_offer);

    // 3. Same 12 pages with XE field -> has_index = true -> should_offer = true
    let xe_xml = format!(
        r#"{sec_xml}<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> XE "Topic" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#
    );
    let xe_pkg = build_pkg(&xe_xml, "");
    let xe_ids = body_block_ids(&xe_pkg);
    let xe_main = xe_pkg.main_part_id();
    let xe_layout = make_layout_from_page_blocks(
        &base_doc,
        &base_page,
        xe_ids[..12]
            .iter()
            .map(|&id| vec![make_para_box(&base_para, xe_main, id)])
            .collect(),
    );
    let xe_assess = assess_document_for_master_conversion(&xe_pkg, &xe_layout);
    assert!(xe_assess.has_index);
    assert!(xe_assess.should_offer);

    // 4. Already master document -> should_offer = false
    let master_xml = r#"<w:p><w:r><w:t>Pre</w:t></w:r></w:p><w:subDoc xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" r:id="rId99"/>"#;
    let master_pkg = build_pkg(master_xml, "");
    let master_assess = assess_document_for_master_conversion(&master_pkg, &toc_layout);
    assert!(!master_assess.should_offer);
}

#[test]
fn split_strategies_handle_headings_sections_page_interval_custom_and_64_cap() {
    let (base_doc, base_page, base_para) = base_layout_template();
    let mut xml = String::new();
    for i in 1..=80 {
        if i % 10 == 1 {
            xml.push_str(&format!(
                    r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>H1 {i}</w:t></w:r></w:p>"#
                ));
        } else {
            xml.push_str(&format!(
                    r#"<w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>H2 {i}</w:t></w:r></w:p>"#
                ));
        }
    }
    xml.push_str(
            r#"<w:p><w:pPr><w:pStyle w:val="Heading3"/><w:sectPr/></w:pPr><w:r><w:t>H3 Break</w:t></w:r></w:p>"#,
        );
    xml.push_str(r#"<w:p><w:r><w:t>Final Section</w:t></w:r></w:p>"#);

    let pkg = build_pkg(&xml, "");
    let ids = body_block_ids(&pkg);
    let main_id = pkg.main_part_id();
    // Put 2 blocks per page on some pages and a continuation-only page
    let mut page_blocks = Vec::new();
    for (i, &id) in ids.iter().enumerate() {
        if i == 15 {
            page_blocks.push(vec![make_para_box(&base_para, main_id, ids[14])]);
        }
        page_blocks.push(vec![make_para_box(&base_para, main_id, id)]);
    }
    let layout = make_layout_from_page_blocks(&base_doc, &base_page, page_blocks);

    let h1 = compute_splits_for_strategy(&pkg, &layout, SplitStrategy::Heading1);
    assert_eq!(h1.len(), 8);
    assert_eq!(h1[0].heading_title, "H1 1");

    // Heading2 includes H1 + H2 = 80 > 64 -> capped to 64, starting at 0
    let h2 = compute_splits_for_strategy(&pkg, &layout, SplitStrategy::Heading2);
    assert_eq!(h2.len(), 64);
    assert_eq!(h2[0].start_block_idx, 0);
    assert!(
        h2.windows(2)
            .all(|w| w[0].start_block_idx < w[1].start_block_idx)
    );

    let h3 = compute_splits_for_strategy(&pkg, &layout, SplitStrategy::Heading3);
    assert_eq!(h3.len(), 64);

    let sections = compute_splits_for_strategy(&pkg, &layout, SplitStrategy::Sections);
    assert_eq!(sections.len(), 2);
    assert_eq!(sections[0].start_block_idx, 0);
    assert_eq!(sections[1].start_block_idx, 81);
    assert_eq!(sections[1].heading_title, "Final Section");

    let by_page = compute_splits_for_strategy(&pkg, &layout, SplitStrategy::PageInterval(15));
    assert!(by_page.len() >= 5);
    assert_eq!(by_page[0].start_block_idx, 0);

    let zero_page = compute_splits_for_strategy(&pkg, &layout, SplitStrategy::PageInterval(0));
    assert!(zero_page.is_empty());

    let custom = compute_splits_for_strategy(&pkg, &layout, SplitStrategy::Custom);
    assert!(custom.is_empty());
}

#[test]
fn derive_paths_sanitizes_layouts_prefixes_duplicates_and_dos_names() {
    let target = Path::new("/tmp/book_out");
    let headings = vec![
        "Overview / Intro?".to_owned(),
        "Overview / Intro?".to_owned(),
        "CON".to_owned(),
    ];

    let same = derive_master_conversion_paths(
        target,
        MasterFolderLayout::SameFolder,
        "",
        "part4_",
        "BookMaster",
        &headings,
    )
    .expect("same folder");
    assert_eq!(same.master_dir, target);
    assert_eq!(same.subdoc_dir, target);
    assert_eq!(same.master_path, target.join("BookMaster.docx"));
    assert_eq!(same.subdocs[0].file_name, "part4_01_Overview_Intro.docx");
    assert_eq!(same.subdocs[1].file_name, "part4_02_Overview_Intro.docx");
    assert_eq!(same.subdocs[2].file_name, "part4_03_Subdocument.docx");
    assert_eq!(same.subdocs[0].relative_uri, "part4_01_Overview_Intro.docx");

    let all_sub = derive_master_conversion_paths(
        target,
        MasterFolderLayout::AllInSubfolder,
        "",
        "",
        "Master.docx",
        &headings,
    )
    .expect("all in subfolder");
    assert_eq!(all_sub.master_dir, target.join("master_document"));
    assert_eq!(all_sub.subdoc_dir, target.join("master_document"));
    assert_eq!(all_sub.subdocs[0].relative_uri, "01_Overview_Intro.docx");

    let subdocs_sub = derive_master_conversion_paths(
        target,
        MasterFolderLayout::SubdocsInSubfolder,
        "chapters",
        "ch_",
        "Master.docx",
        &["Same".to_owned(), "Same".to_owned()],
    )
    .expect("subdocs in subfolder");
    assert_eq!(subdocs_sub.master_dir, target);
    assert_eq!(subdocs_sub.subdoc_dir, target.join("chapters"));
    assert_eq!(
        subdocs_sub.subdocs[0].relative_uri,
        "chapters/ch_01_Same.docx"
    );

    // Explicit duplicate overrides deduplicate cleanly and avoid master filename collision
    let overrides = derive_master_conversion_paths_with_overrides(
        target,
        MasterFolderLayout::SameFolder,
        "",
        "",
        "Master.docx",
        &["A".to_owned(), "B".to_owned(), "C".to_owned()],
        Some(&[
            "Master.docx".to_owned(),
            "Chapter".to_owned(),
            "Chapter.docx".to_owned(),
        ]),
    )
    .expect("overrides");
    assert_eq!(overrides.subdocs[0].file_name, "Master_2.docx");
    assert_eq!(overrides.subdocs[1].file_name, "Chapter.docx");
    assert_eq!(overrides.subdocs[2].file_name, "Chapter_2.docx");

    // Reject traversal, colons, slashes, DOS reserved names
    for bad_master in ["CON", "LPT1.docx", "../evil.docx", "a/b.docx", "C:x.docx"] {
        assert!(
            matches!(
                derive_master_conversion_paths(
                    target,
                    MasterFolderLayout::SameFolder,
                    "",
                    "",
                    bad_master,
                    &["Ch1".to_owned()],
                ),
                Err(CommandError::BadRequest(_))
            ),
            "expected BadRequest for `{bad_master}`"
        );
    }
    for bad_subfolder in ["../sub", "a/b", "C:sub", "PRN", "AUX.txt"] {
        assert!(
            matches!(
                derive_master_conversion_paths(
                    target,
                    MasterFolderLayout::SubdocsInSubfolder,
                    bad_subfolder,
                    "",
                    "Master.docx",
                    &["Ch1".to_owned()],
                ),
                Err(CommandError::BadRequest(_))
            ),
            "expected BadRequest for subfolder `{bad_subfolder}`"
        );
    }
}

fn build_pkg_with_app_xml(body_xml: &str, app_pages: Option<u32>) -> OoxmlPackage {
    let mut ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    let mut root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>"#
    );
    let app_xml = app_pages.map(|p| {
            ct.push_str(&format!(
                r#"<Override PartName="/docProps/app.xml" ContentType="{}"/>"#,
                rocx_store::CONTENT_TYPE_EXTENDED_PROPERTIES
            ));
            root_rels.push_str(&format!(
                r#"<Relationship Id="rId2" Type="{}" Target="docProps/app.xml"/>"#,
                rocx_store::REL_TYPE_EXTENDED_PROPERTIES
            ));
            format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Pages>{p}</Pages></Properties>"#
            )
        });
    ct.push_str("</Types>");
    root_rels.push_str("</Relationships>");
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
            </w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let mut entries = vec![
        ("[Content_Types].xml".to_owned(), ct.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.into_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.into_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.into_bytes()),
    ];
    if let Some(app) = app_xml {
        entries.push(("docProps/app.xml".to_owned(), app.into_bytes()));
    }
    let borrowed: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let bytes = write_zip_deterministic(&borrowed).expect("write zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

#[test]
fn layout_optional_estimation_uses_app_xml_rendered_breaks_and_block_fallback() {
    // 1. docProps/app.xml <Pages> + <w:lastRenderedPageBreak/>
    let body_with_breaks = concat!(
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Ch 1</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>Intro</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:lastRenderedPageBreak/><w:t>Ch 2</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:lastRenderedPageBreak/><w:t>Body p3</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:lastRenderedPageBreak/><w:t>Ch 3</w:t></w:r></w:p>"#,
    );
    let app_pkg = build_pkg_with_app_xml(body_with_breaks, Some(40));
    let app_assess = assess_document_for_master_conversion_opt(&app_pkg, None);
    assert_eq!(app_assess.page_count, 40);
    assert!(app_assess.should_offer);
    assert_eq!(app_assess.recommended_strategy, SplitStrategy::Heading1);
    assert_eq!(app_assess.suggested_splits.len(), 3);
    assert_eq!(app_assess.suggested_splits[0].page_index, 0);
    assert!(app_assess.suggested_splits[1].page_index > 0);
    assert!(app_assess.suggested_splits[2].page_index > app_assess.suggested_splits[1].page_index);

    // 2. No docProps/app.xml, relies on <w:lastRenderedPageBreak/> count + 1
    let mut breaks_only_xml = String::from(
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Part A</w:t></w:r></w:p>"#,
    );
    for i in 1..=20 {
        if i == 10 {
            breaks_only_xml.push_str(
                    r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:lastRenderedPageBreak/><w:t>Part B</w:t></w:r></w:p>"#,
                );
        } else {
            breaks_only_xml.push_str(&format!(
                r#"<w:p><w:r><w:lastRenderedPageBreak/><w:t>Page {i}</w:t></w:r></w:p>"#
            ));
        }
    }
    let breaks_pkg = build_pkg_with_app_xml(&breaks_only_xml, None);
    let breaks_assess = assess_document_for_master_conversion_opt(&breaks_pkg, None);
    assert_eq!(breaks_assess.page_count, 21);
    assert!(breaks_assess.should_offer);
    assert_eq!(breaks_assess.suggested_splits.len(), 2);
    assert_eq!(breaks_assess.suggested_splits[0].page_index, 0);
    assert_eq!(breaks_assess.suggested_splits[1].page_index, 10);

    let page_interval_splits =
        compute_splits_for_strategy_opt(&breaks_pkg, None, SplitStrategy::PageInterval(10));
    assert_eq!(page_interval_splits.len(), 3);
    assert_eq!(page_interval_splits[0].page_index, 0);
    assert_eq!(page_interval_splits[1].page_index, 10);
    assert_eq!(page_interval_splits[2].page_index, 20);

    // 3. No app.xml, no lastRenderedPageBreak -> fallback (movable_blocks / 35).max(1)
    let mut dense_xml = String::new();
    for i in 0..700 {
        if i == 0 || i == 350 {
            dense_xml.push_str(&format!(
                    r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Head {i}</w:t></w:r></w:p>"#
                ));
        } else {
            dense_xml.push_str(&format!(r#"<w:p><w:r><w:t>Block {i}</w:t></w:r></w:p>"#));
        }
    }
    let dense_pkg = build_pkg_with_app_xml(&dense_xml, None);
    let dense_assess = assess_document_for_master_conversion_opt(&dense_pkg, None);
    assert_eq!(dense_assess.page_count, 20);
    assert!(dense_assess.should_offer);
    assert_eq!(dense_assess.suggested_splits[0].page_index, 0);
    assert_eq!(dense_assess.suggested_splits[1].page_index, 10);
}
