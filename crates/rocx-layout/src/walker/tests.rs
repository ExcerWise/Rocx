use std::collections::BTreeSet;

use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits, RevisionKind};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
    OPC_RELS_NS, OoxmlNode, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, WML_NS,
    project_paragraph_for_markup_mode, write_zip_deterministic,
};

use super::{
    InlineToken, MarkupCatalog, MarkupWalkOptions, StoryBlock, find_wml_child,
    walk_paragraph_inlines_for_mode, walk_story_blocks_for_mode,
};
use crate::cascade::StyleCascade;
use crate::compat::CompatibilityProfile;
use crate::theme::ThemeCatalog;

fn build_walker_pkg(doc_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
    ])
    .expect("zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0
}

#[test]
fn walk_paragraph_inlines_for_mode_aligns_with_store_projection_and_filters() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:pPr><w:pStyle w:val="RocxTextBlock"/></w:pPr>
                <w:commentRangeStart w:id="7"/>
                <w:r><w:t xml:space="preserve">😀&#x2028;row&#x9;end</w:t><w:tab/></w:r>
                <w:ins w:id="1" w:author="Alice"><w:r><w:t xml:space="preserve">new </w:t></w:r></w:ins>
                <w:del w:id="2" w:author="Bob"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del>
                <w:moveFrom w:id="3" w:author="Bob"><w:r><w:delText>mv0</w:delText></w:r></w:moveFrom>
                <w:moveTo w:id="4" w:author="Alice"><w:r><w:t>mv1</w:t><w:br/></w:r></w:moveTo>
                <w:commentRangeEnd w:id="7"/>
                <w:r><w:rPr><w:b/><w:rPrChange w:id="5" w:author="Alice"><w:rPr/></w:rPrChange></w:rPr><w:t>fmt</w:t></w:r>
            </w:p></w:body></w:document>"#
    );
    let pkg = build_walker_pkg(&doc);
    let theme = ThemeCatalog::from_package(&pkg);
    let compat = CompatibilityProfile::from_package(&pkg);
    let cascade = StyleCascade::from_package(&pkg, &theme, &compat);
    let body = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .expect("body");
    let para = find_wml_child(body, "p").expect("p");
    let para_style = cascade.resolve_paragraph(None, None, None);

    let filters = [
        MarkupFilter::default(),
        MarkupFilter {
            hidden_authors: BTreeSet::from(["Bob".to_owned()]),
            ..Default::default()
        },
        MarkupFilter {
            show_insertions_deletions: false,
            ..Default::default()
        },
        MarkupFilter {
            show_formatting: false,
            show_comments: false,
            ..Default::default()
        },
    ];

    for mode in [
        MarkupViewMode::NoMarkup,
        MarkupViewMode::SimpleMarkup,
        MarkupViewMode::AllMarkup,
        MarkupViewMode::Original,
    ] {
        let catalog = MarkupCatalog::from_package_for_mode(&pkg, mode);
        let (blocks, _) = walk_story_blocks_for_mode(pkg.main_part_id(), body, mode, &filters[0]);
        assert_eq!(blocks.len(), 1);
        for filter in &filters {
            let mut open_comments = Vec::new();
            let walked = walk_paragraph_inlines_for_mode(
                &pkg,
                pkg.main_part_id(),
                &cascade,
                &para_style,
                para,
                MarkupWalkOptions {
                    mode,
                    filter,
                    catalog: Some(&catalog),
                    enclosing_block_rev: None,
                    block_allow_del_text: false,
                },
                &mut open_comments,
            );
            assert!(
                walked
                    .tokens
                    .iter()
                    .any(|t| matches!(t, InlineToken::Break { utf16_start: 2, .. }))
            );
            assert!(
                walked
                    .tokens
                    .iter()
                    .any(|t| matches!(t, InlineToken::Tab { utf16_start: 6, .. }))
            );
            let projected = project_paragraph_for_markup_mode(para, mode, filter);
            assert_eq!(
                walked.total_utf16_len as usize,
                projected.text.encode_utf16().count(),
                "UTF-16 length mismatch in {mode:?} / {filter:?}"
            );
            if mode == MarkupViewMode::AllMarkup {
                let has_ins = walked.tokens.iter().any(|t| {
                    matches!(
                        t,
                        InlineToken::Text {
                            revision_decoration: Some(dec),
                            ..
                        } if dec.kind == RevisionKind::Insertion
                    )
                });
                assert_eq!(
                    has_ins,
                    filter.show_insertions_deletions && filter.is_author_visible("Alice")
                );
            }
        }
    }
}

#[test]
fn walk_paragraph_inlines_caps_nested_run_revision_depth_at_max_inline_depth() {
    let nesting_pairs = super::MAX_INLINE_DEPTH + 8;
    let mut nested = String::from("<w:r><w:t>too_deep</w:t></w:r>");
    for idx in 0..nesting_pairs {
        nested = format!(r#"<w:r><w:ins w:id="{idx}" w:author="Alice">{nested}</w:ins></w:r>"#);
    }
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:r><w:t>top</w:t></w:r>
                {nested}
                <w:r><w:t>after</w:t></w:r>
            </w:p></w:body></w:document>"#
    );
    let pkg = build_walker_pkg(&doc);
    let theme = ThemeCatalog::from_package(&pkg);
    let compat = CompatibilityProfile::from_package(&pkg);
    let cascade = StyleCascade::from_package(&pkg, &theme, &compat);
    let body = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .expect("body");
    let para = find_wml_child(body, "p").expect("p");
    let para_style = cascade.resolve_paragraph(None, None, None);
    let filter = MarkupFilter::default();

    for mode in [
        MarkupViewMode::NoMarkup,
        MarkupViewMode::SimpleMarkup,
        MarkupViewMode::AllMarkup,
        MarkupViewMode::Original,
    ] {
        let catalog = MarkupCatalog::from_package_for_mode(&pkg, mode);
        let mut open_comments = Vec::new();
        let walked = walk_paragraph_inlines_for_mode(
            &pkg,
            pkg.main_part_id(),
            &cascade,
            &para_style,
            para,
            MarkupWalkOptions {
                mode,
                filter: &filter,
                catalog: Some(&catalog),
                enclosing_block_rev: None,
                block_allow_del_text: false,
            },
            &mut open_comments,
        );
        let combined: String = walked
            .tokens
            .iter()
            .filter_map(|t| match t {
                InlineToken::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(combined.contains("top"), "missing prefix in {mode:?}");
        assert!(combined.contains("after"), "missing suffix in {mode:?}");
        assert!(
            !combined.contains("too_deep"),
            "depth cap failed to truncate nested <w:r><w:ins> in {mode:?}"
        );
    }
}

#[test]
fn original_mode_preserves_paragraph_embedded_sect_pr_with_ppr_change_and_detects_mark_rpr_change()
{
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr>
                        <w:jc w:val="right"/>
                        <w:rPr><w:b/><w:rPrChange w:id="2" w:author="Bob"><w:rPr/></w:rPrChange></w:rPr>
                        <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
                        <w:pPrChange w:id="1" w:author="Alice">
                            <w:pPr><w:jc w:val="left"/></w:pPr>
                        </w:pPrChange>
                    </w:pPr>
                    <w:r><w:t>Section 1</w:t></w:r>
                </w:p>
                <w:p><w:r><w:t>Section 2</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="15840" w:h="12240"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = build_walker_pkg(&doc);
    let body = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .expect("body");
    let filter = MarkupFilter::default();

    for mode in [
        MarkupViewMode::NoMarkup,
        MarkupViewMode::SimpleMarkup,
        MarkupViewMode::AllMarkup,
        MarkupViewMode::Original,
    ] {
        let (blocks, trailing_sect_pr) =
            walk_story_blocks_for_mode(pkg.main_part_id(), body, mode, &filter);
        assert_eq!(blocks.len(), 2);
        assert!(trailing_sect_pr.is_some());
        let StoryBlock::Paragraph(sp0) = &blocks[0] else {
            panic!("expected first block paragraph");
        };
        assert!(
            sp0.sect_pr.is_some(),
            "paragraph-embedded sectPr must survive in {mode:?}"
        );
    }

    // Also verify <w:pPr><w:rPr><w:rPrChange> without <w:pPrChange> triggers mark change bar.
    let rpr_only_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:pPr><w:rPr><w:b/><w:rPrChange w:id="2" w:author="Bob"><w:rPr/></w:rPrChange></w:rPr></w:pPr>
                <w:r><w:t>Mark fmt</w:t></w:r>
            </w:p></w:body></w:document>"#
    );
    let rpr_pkg = build_walker_pkg(&rpr_only_doc);
    let rpr_body = rpr_pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .expect("body");
    let para = find_wml_child(rpr_body, "p").expect("p");
    let theme = ThemeCatalog::from_package(&rpr_pkg);
    let compat = CompatibilityProfile::from_package(&rpr_pkg);
    let cascade = StyleCascade::from_package(&rpr_pkg, &theme, &compat);
    let para_style = cascade.resolve_paragraph(None, None, None);
    let catalog = MarkupCatalog::from_package_for_mode(&rpr_pkg, MarkupViewMode::AllMarkup);

    for mode in [MarkupViewMode::AllMarkup, MarkupViewMode::SimpleMarkup] {
        let mut open = Vec::new();
        let walked = walk_paragraph_inlines_for_mode(
            &rpr_pkg,
            rpr_pkg.main_part_id(),
            &cascade,
            &para_style,
            para,
            MarkupWalkOptions {
                mode,
                filter: &filter,
                catalog: Some(&catalog),
                enclosing_block_rev: None,
                block_allow_del_text: false,
            },
            &mut open,
        );
        assert!(
            walked.ppr_change_author.is_some(),
            "expected bar in {mode:?}"
        );
    }
    let hide_fmt = MarkupFilter {
        show_formatting: false,
        ..Default::default()
    };
    let mut open = Vec::new();
    let walked_hidden = walk_paragraph_inlines_for_mode(
        &rpr_pkg,
        rpr_pkg.main_part_id(),
        &cascade,
        &para_style,
        para,
        MarkupWalkOptions {
            mode: MarkupViewMode::AllMarkup,
            filter: &hide_fmt,
            catalog: Some(&catalog),
            enclosing_block_rev: None,
            block_allow_del_text: false,
        },
        &mut open,
    );
    assert_eq!(walked_hidden.ppr_change_author, None);
}

#[test]
fn walker_handles_alternate_content_sdt_hyperlinks_moves_and_special_inlines() {
    let mc_ns = rocx_store::MC_NS;
    let w14_ns = rocx_store::W14_NS;
    let wps_ns = rocx_store::WPS_NS;
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{mc_ns}" xmlns:w14="{w14_ns}" xmlns:wps="{wps_ns}" xmlns:unknownNs="urn:example:unsupported"><w:body>
                <w:p>
                    <w:hyperlink w:anchor="BmTarget"><w:r><w:t>GoBm</w:t></w:r></w:hyperlink>
                    <w:sdt><w:sdtPr><w14:checkbox><w14:checked w14:val="1"/></w14:checkbox></w:sdtPr><w:sdtContent><w:r><w:t>☑</w:t></w:r></w:sdtContent></w:sdt>
                    <w:fldSimple w:instr="DATE"><w:r><w:t>2026</w:t></w:r></w:fldSimple>
                    <w:r><w:fldChar w:fldCharType="begin"/><w:instrText>PAGE</w:instrText><w:fldChar w:fldCharType="separate"/><w:t>1</w:t><w:fldChar w:fldCharType="end"/></w:r>
                    <mc:AlternateContent><mc:Choice Requires="wps"><w:r><w:t>Choice</w:t></w:r></mc:Choice><mc:Fallback><w:r><w:t>Fallback</w:t></w:r></mc:Fallback></mc:AlternateContent>
                    <mc:AlternateContent><mc:Choice Requires="unknownNs"><w:r><w:t>HiddenChoice</w:t></w:r></mc:Choice><mc:Fallback><w:r><w:t>AltUsed</w:t></w:r></mc:Fallback></mc:AlternateContent>
                    <w:moveFrom w:id="20" w:author="Alice"><w:r><w:t>MovedOut</w:t></w:r></w:moveFrom>
                    <w:moveTo w:id="21" w:author="Alice"><w:r><w:t>MovedIn</w:t></w:r></w:moveTo>
                    <w:r><w:noBreakHyphen/><w:softHyphen/><w:sym w:font="Symbol" w:char="F061"/></w:r>
                </w:p>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = crate::tests::bundled_measurer();
    for mode in [
        MarkupViewMode::NoMarkup,
        MarkupViewMode::AllMarkup,
        MarkupViewMode::Original,
    ] {
        let layout = crate::line_break::layout_document_full(
            &pkg,
            &measurer,
            None,
            &crate::line_break::LayoutOptions {
                markup_mode: mode,
                ..crate::line_break::LayoutOptions::default()
            },
        )
        .expect("walk layout");
        assert!(!layout.pages.is_empty());
    }
    let body = pkg.main_part().root.as_ref();
    let para_el = body
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .and_then(|b| {
            b.children
                .iter()
                .filter_map(rocx_store::OoxmlNode::as_element)
                .find(|e| e.is_wml("p"))
        })
        .expect("paragraph");
    let theme = crate::theme::ThemeCatalog::default();
    let compat = crate::compat::CompatibilityProfile::default();
    let cascade = crate::cascade::StyleCascade::from_package(&pkg, &theme, &compat);
    let para_style = cascade.resolve_paragraph(None, None, None);
    let walked =
        super::walk_paragraph_inlines(&pkg, pkg.main_part_id(), &cascade, &para_style, para_el);
    let texts: String = walked
        .tokens
        .iter()
        .filter_map(|tok| match tok {
            super::InlineToken::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(texts.contains("Choice"), "expected Choice in {texts:?}");
    assert!(
        !texts.contains("Fallback"),
        "unexpected Fallback in {texts:?}"
    );
    assert!(
        !texts.contains("HiddenChoice"),
        "unexpected HiddenChoice in {texts:?}"
    );
    assert!(texts.contains("AltUsed"), "expected AltUsed in {texts:?}");
}

fn build_pkg_with_subdoc_rels(body_xml: &str, rels: &[(&str, &str)]) -> rocx_store::OoxmlPackage {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
        OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, REL_TYPE_SUBDOCUMENT,
        write_zip_deterministic,
    };
    let rels_ns = rocx_store::RELS_NS;
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let mut doc_rel_entries =
        format!(r#"<Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>"#);
    for (id, target) in rels {
        doc_rel_entries.push_str(&format!(
                r#"<Relationship Id="{id}" Type="{REL_TYPE_SUBDOCUMENT}" Target="{target}" TargetMode="External"/>"#
            ));
    }
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}">{doc_rel_entries}</Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{rels_ns}"><w:body>{body_xml}</w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
    ])
    .expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
    pkg
}

#[test]
fn walker_handles_word_authored_paragraph_subdoc_mixed_and_legacy_bare() {
    use super::{StoryBlock, walk_story_blocks_with_package_for_mode};
    use crate::model::BlockBox;
    use rocx_store::NodeKind;

    let pkg = build_pkg_with_subdoc_rels(
        r#"
            <w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:subDoc r:id="rId10"/></w:p>
            <w:p><w:r><w:t>Lead</w:t></w:r><w:subDoc r:id="rId11"/></w:p>
            <w:subDoc r:id="rId12"/>
            <w:p><w:pPr><w:sectPr/></w:pPr><w:subDoc r:id="rId13"/></w:p>
            <w:p><w:r><w:t>After</w:t></w:r></w:p>
            <w:sectPr/>
            "#,
        &[
            ("rId10", "chapters/ch1.docx"),
            ("rId11", "chapters/ch2.docx"),
            ("rId12", "chapters/ch3.docx"),
            ("rId13", "chapters/ch4.docx"),
        ],
    );
    let body = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body)
        .expect("body");
    let (blocks, trailing_sect_pr) = walk_story_blocks_with_package_for_mode(
        &pkg,
        pkg.main_part_id(),
        body,
        MarkupViewMode::NoMarkup,
        &MarkupFilter::default(),
    );
    assert!(trailing_sect_pr.is_some());
    // Expect:
    // 0: SubDocument(rId10, chapters/ch1.docx)  [subDoc-only <w:p> without sectPr]
    // 1: Paragraph("Lead")
    // 2: SubDocument(rId11, chapters/ch2.docx)  [mixed <w:p>]
    // 3: SubDocument(rId12, chapters/ch3.docx)  [bare <w:subDoc>]
    // 4: SubDocument(rId13, chapters/ch4.docx)  [subDoc-only <w:p> with sectPr]
    // 5: Paragraph(sect_pr = Some(...))         [preserves section break]
    // 6: Paragraph("After")
    assert_eq!(blocks.len(), 7);
    assert!(matches!(
        &blocks[0],
        StoryBlock::SubDocument { rel_id, target_path, .. }
            if rel_id == "rId10" && target_path == "chapters/ch1.docx"
    ));
    assert!(matches!(&blocks[1], StoryBlock::Paragraph(_)));
    assert!(matches!(
        &blocks[2],
        StoryBlock::SubDocument { rel_id, target_path, .. }
            if rel_id == "rId11" && target_path == "chapters/ch2.docx"
    ));
    assert!(matches!(
        &blocks[3],
        StoryBlock::SubDocument { rel_id, target_path, .. }
            if rel_id == "rId12" && target_path == "chapters/ch3.docx"
    ));
    assert!(matches!(
        &blocks[4],
        StoryBlock::SubDocument { rel_id, target_path, .. }
            if rel_id == "rId13" && target_path == "chapters/ch4.docx"
    ));
    assert!(matches!(&blocks[5], StoryBlock::Paragraph(sp) if sp.sect_pr.is_some()));
    assert!(matches!(&blocks[6], StoryBlock::Paragraph(_)));

    // Full layout also produces SubDocumentBox cards for all 4 subdocs.
    let measurer = crate::tests::bundled_measurer();
    let layout = crate::line_break::layout_document_full(
        &pkg,
        &measurer,
        None,
        &crate::line_break::LayoutOptions::default(),
    )
    .expect("layout");
    let subdoc_targets: Vec<String> = layout
        .pages
        .iter()
        .flat_map(|p| p.columns.iter())
        .flat_map(|c| c.blocks.iter())
        .filter_map(|b| match b {
            BlockBox::SubDocument(sd) => Some(sd.target_path.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        subdoc_targets,
        vec![
            "chapters/ch1.docx",
            "chapters/ch2.docx",
            "chapters/ch3.docx",
            "chapters/ch4.docx",
        ]
    );
}

#[test]
fn walker_unwraps_process_content_and_nested_alternate_content_losslessly() {
    let mc_ns = rocx_store::MC_NS;
    let wps_ns = rocx_store::WPS_NS;
    let w14_ns = rocx_store::W14_NS;
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{mc_ns}" xmlns:wps="{wps_ns}" xmlns:w14="{w14_ns}"
              xmlns:ext="urn:example:ext" xmlns:qual="urn:example:qual"
              mc:Ignorable="ext qual" mc:ProcessContent="ext:* qual:keep">
              <w:body>
                <ext:blockWrap>
                  <w:p>
                    <ext:inlineWrap><w:r><w:t>Wild</w:t></w:r></ext:inlineWrap>
                    <qual:keep><w:r><w:t>Qual</w:t></w:r></qual:keep>
                    <qual:drop><w:r><w:t>Dropped</w:t></w:r></qual:drop>
                    <mc:AlternateContent>
                      <mc:Choice Requires="qual"><w:r><w:t>Bad1</w:t></w:r></mc:Choice>
                      <mc:Choice Requires="wps w14">
                        <mc:AlternateContent>
                          <mc:Choice Requires="qual"><w:r><w:t>Bad2</w:t></w:r></mc:Choice>
                          <mc:Fallback><w:r><w:t>NestedOk</w:t></w:r></mc:Fallback>
                        </mc:AlternateContent>
                      </mc:Choice>
                      <mc:Fallback><w:r><w:t>OuterFb</w:t></w:r></mc:Fallback>
                    </mc:AlternateContent>
                  </w:p>
                </ext:blockWrap>
                <qual:dropBlock><w:p><w:r><w:t>SkippedBlock</w:t></w:r></w:p></qual:dropBlock>
              </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);

    let body = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == rocx_store::NodeKind::Body)
        .expect("body");
    let (blocks, _) = super::walk_story_blocks_with_package_for_mode(
        &pkg,
        pkg.main_part_id(),
        body,
        MarkupViewMode::NoMarkup,
        &MarkupFilter::default(),
    );
    assert_eq!(blocks.len(), 1);
    let StoryBlock::Paragraph(sp) = &blocks[0] else {
        panic!("expected paragraph");
    };

    let theme = crate::theme::ThemeCatalog::default();
    let compat = crate::compat::CompatibilityProfile::default();
    let cascade = crate::cascade::StyleCascade::from_package(&pkg, &theme, &compat);
    let para_style = cascade.resolve_paragraph(None, None, None);
    let walked =
        super::walk_paragraph_inlines(&pkg, pkg.main_part_id(), &cascade, &para_style, &sp.element);
    let texts: String = walked
        .tokens
        .iter()
        .filter_map(|tok| match tok {
            InlineToken::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, "WildQualNestedOk");
}

#[test]
fn walker_propagates_ancestor_mce_scope_into_table_cells_and_wrappers() {
    let mc_ns = rocx_store::MC_NS;
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{mc_ns}"
              xmlns:rootext="urn:example:root-ext" xmlns:rootdrop="urn:example:root-drop"
              mc:Ignorable="rootext rootdrop" mc:ProcessContent="rootext:*">
              <w:body xmlns:bodyext="urn:example:body-ext" mc:Ignorable="bodyext" mc:ProcessContent="bodyext:*">
                <w:sdt xmlns:sdtext="urn:example:sdt-ext" mc:Ignorable="sdtext" mc:ProcessContent="sdtext:*">
                  <w:sdtContent>
                    <w:ins w:id="1" w:author="Tester" xmlns:insext="urn:example:ins-ext" mc:Ignorable="insext" mc:ProcessContent="insext:*">
                      <bodyext:outer xmlns:wrapext="urn:example:wrap-ext" mc:Ignorable="wrapext" mc:ProcessContent="wrapext:*">
                        <w:p>
                          <sdtext:a><insext:b><wrapext:c><w:r><w:t>BodyWrapper</w:t></w:r></wrapext:c></insext:b></sdtext:a>
                        </w:p>
                        <w:tbl>
                          <w:tr>
                            <w:tc>
                              <rootext:cellKeep><sdtext:cellSdt><w:p><w:r><w:t>CellInherited</w:t></w:r></w:p></sdtext:cellSdt></rootext:cellKeep>
                              <rootdrop:cellDrop><w:p><w:r><w:t>CellDropped</w:t></w:r></w:p></rootdrop:cellDrop>
                            </w:tc>
                          </w:tr>
                        </w:tbl>
                      </bodyext:outer>
                    </w:ins>
                  </w:sdtContent>
                </w:sdt>
              </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);

    let body = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == rocx_store::NodeKind::Body)
        .expect("body");
    let (blocks, _) = super::walk_story_blocks_with_package_for_mode(
        &pkg,
        pkg.main_part_id(),
        body,
        MarkupViewMode::NoMarkup,
        &MarkupFilter::default(),
    );
    assert_eq!(blocks.len(), 2);

    let StoryBlock::Paragraph(sp) = &blocks[0] else {
        panic!("expected paragraph");
    };
    assert!(sp.mce_scope.is_rooted());
    assert!(sp.mce_scope.resolve_prefix(Some("sdtext")).is_some());
    assert!(sp.mce_scope.resolve_prefix(Some("insext")).is_some());
    assert!(sp.mce_scope.resolve_prefix(Some("wrapext")).is_some());

    let theme = crate::theme::ThemeCatalog::default();
    let compat = crate::compat::CompatibilityProfile::default();
    let cascade = crate::cascade::StyleCascade::from_package(&pkg, &theme, &compat);
    let para_style = cascade.resolve_paragraph(None, None, None);
    let mut no_comments = Vec::new();
    let walked = super::walk_paragraph_inlines_for_story(
        &pkg,
        &cascade,
        &para_style,
        sp,
        MarkupWalkOptions::no_markup(&MarkupFilter::default()),
        &mut no_comments,
    );
    let p_text: String = walked
        .tokens
        .iter()
        .filter_map(|tok| match tok {
            InlineToken::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(p_text, "BodyWrapper");

    let StoryBlock::Table(tbl) = &blocks[1] else {
        panic!("expected table");
    };
    let tr = tbl.element.children[0].as_element().unwrap();
    let tc = tr.children[0].as_element().unwrap();
    let cell_scope = tbl.mce_scope.push_element(tr).push_element(tc).into_owned();
    let cell_blocks = super::walk_table_cell_blocks_with_scope_for_mode(
        &tbl.part_id,
        tc,
        MarkupViewMode::NoMarkup,
        &MarkupFilter::default(),
        &cell_scope,
    );
    assert_eq!(cell_blocks.len(), 1);
    let StoryBlock::Paragraph(cell_sp) = &cell_blocks[0] else {
        panic!("expected cell paragraph");
    };
    assert_eq!(
        cell_sp
            .element
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("r"))
            .count(),
        1
    );

    // Also verify full layout pagination renders CellInherited (13 UTF-16 units) and omits CellDropped.
    let measurer = crate::tests::bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("layout");
    let cell_paras: Vec<&crate::ParagraphBox> = layout
        .pages
        .iter()
        .flat_map(|p| p.columns.iter())
        .flat_map(|c| c.blocks.iter())
        .filter_map(|b| match b {
            crate::BlockBox::Table(t) => Some(t),
            _ => None,
        })
        .flat_map(|t| t.rows.iter())
        .flat_map(|r| r.cells.iter())
        .flat_map(|c| c.blocks.iter())
        .filter_map(|b| match b {
            crate::BlockBox::Paragraph(p) => Some(p.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(cell_paras.len(), 1);
    assert_eq!(
        cell_paras[0].utf16_len,
        "CellInherited".encode_utf16().count() as u32
    );
}

#[test]
fn walks_all_eight_gallery_and_repeating_section_sdt_kinds() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w15="{W15_NS}">
                <w:body>
                    <w:sdt><w:sdtPr><w:group/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>G</w:t></w:r></w:p></w:sdtContent></w:sdt>
                    <w:sdt><w:sdtPr><w:equation/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>E</w:t></w:r></w:p></w:sdtContent></w:sdt>
                    <w:sdt><w:sdtPr><w:citation/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>C</w:t></w:r></w:p></w:sdtContent></w:sdt>
                    <w:sdt><w:sdtPr><w:bibliography/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>B</w:t></w:r></w:p></w:sdtContent></w:sdt>
                    <w:sdt><w:sdtPr><w:docPartObj/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>DO</w:t></w:r></w:p></w:sdtContent></w:sdt>
                    <w:sdt><w:sdtPr><w:docPartList/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>DL</w:t></w:r></w:p></w:sdtContent></w:sdt>
                    <w:sdt><w:sdtPr><w15:repeatingSection/></w:sdtPr><w:sdtContent>
                        <w:sdt><w:sdtPr><w15:repeatingSectionItem/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Item</w:t></w:r></w:p></w:sdtContent></w:sdt>
                    </w:sdtContent></w:sdt>
                </w:body>
            </w:document>"#,
        W15_NS = rocx_store::W15_NS
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let body = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == rocx_store::NodeKind::Body)
        .unwrap();
    let (blocks, _) = super::walk_story_blocks(pkg.main_part_id(), body);
    assert_eq!(blocks.len(), 7);
    let expected_kinds = [
        "group",
        "equation",
        "citation",
        "bibliography",
        "docPartObj",
        "docPartList",
        "repeatingSection",
    ];
    for (idx, exp) in expected_kinds.iter().enumerate() {
        let StoryBlock::Paragraph(sp) = &blocks[idx] else {
            panic!("expected wrapped paragraph at {idx}");
        };
        let box_kind = sp.enclosing_sdts[0].to_control_box("x", false);
        assert_eq!(box_kind.control_kind.as_ref(), *exp);
        if idx == 6 {
            assert_eq!(
                sp.enclosing_sdts[1]
                    .to_control_box("x", false)
                    .control_kind
                    .as_ref(),
                "repeatingSectionItem"
            );
        }
    }
}

#[test]
fn demoted_generic_paragraph_with_bare_text_still_walks_all_runs() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:t>AA</w:t></w:r>
                        <w:bookmarkStart w:id="0" w:name="B1"/>
                        <w:r><w:t>A</w:t></w:r>
                        B
                        <w:r><w:t>BB</w:t></w:r>
                        <w:bookmarkEnd w:id="0"/>
                        <w:r><w:t>CCCDDD</w:t></w:r>
                    </w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let body = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .unwrap();
    // Confirm rocx-store demoted the malformed `<w:p>` to Generic due to bare `"B"`.
    let p_el = body
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("p"))
        .unwrap();
    assert_eq!(p_el.kind, rocx_store::NodeKind::Generic);

    let (blocks, _) = super::walk_story_blocks(pkg.main_part_id(), body);
    assert_eq!(
        blocks.len(),
        1,
        "demoted Generic <w:p> must still walk as a StoryBlock::Paragraph"
    );
    let StoryBlock::Paragraph(sp) = &blocks[0] else {
        panic!("expected paragraph");
    };
    let cascade = crate::StyleCascade::from_package(
        &pkg,
        &crate::ThemeCatalog::default(),
        &crate::CompatibilityProfile::default(),
    );
    let para_style = cascade.resolve_paragraph(None, sp.p_pr.as_deref(), None);
    let walked =
        super::walk_paragraph_inlines(&pkg, pkg.main_part_id(), &cascade, &para_style, &sp.element);
    let text: String = walked
        .tokens
        .iter()
        .filter_map(|t| match t {
            super::InlineToken::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "AAABBCCCDDD");
}
