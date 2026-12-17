use rocx_contracts::ResourceLimits;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, CONTENT_TYPE_THEME, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
    REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES,
    REL_TYPE_THEME, WML_NS, write_zip_deterministic,
};

use crate::{
    CompatibilityModeClass, CompatibilityProfile, CompatibilityRule, NumberingResolver,
    NumberingSuffix, RgbColor, SettingState, StyleCascade, TableCellStyleContext, TableLookFlags,
    ThemeCatalog, apply_theme_tint_shade,
};

pub(crate) struct ExtraTestPart<'a> {
    pub(crate) part_path: &'a str,
    pub(crate) content_type: &'a str,
    pub(crate) rel_id: &'a str,
    pub(crate) rel_type: &'a str,
    pub(crate) target: &'a str,
    pub(crate) xml: &'a str,
}

pub(crate) fn build_test_pkg(
    doc_xml: &str,
    styles_xml: &str,
    settings_xml: &str,
    theme_xml: Option<&str>,
    numbering_xml: Option<&str>,
) -> OoxmlPackage {
    build_test_pkg_extra(
        doc_xml,
        styles_xml,
        settings_xml,
        theme_xml,
        numbering_xml,
        &[],
    )
}

pub(crate) fn build_test_pkg_extra(
    doc_xml: &str,
    styles_xml: &str,
    settings_xml: &str,
    theme_xml: Option<&str>,
    numbering_xml: Option<&str>,
    extras: &[ExtraTestPart<'_>],
) -> OoxmlPackage {
    let mut ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    let mut doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
    );
    let mut extra_entries: Vec<(String, Vec<u8>)> = Vec::new();
    if let Some(theme) = theme_xml {
        ct.push_str(&format!(
            r#"<Override PartName="/word/theme/theme1.xml" ContentType="{CONTENT_TYPE_THEME}"/>"#
        ));
        doc_rels.push_str(&format!(
            r#"<Relationship Id="rId3" Type="{REL_TYPE_THEME}" Target="theme/theme1.xml"/>"#
        ));
        extra_entries.push((
            "word/theme/theme1.xml".to_owned(),
            theme.as_bytes().to_vec(),
        ));
    }
    if let Some(numbering) = numbering_xml {
        ct.push_str(&format!(
            r#"<Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>"#
        ));
        doc_rels.push_str(&format!(
            r#"<Relationship Id="rId4" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>"#
        ));
        extra_entries.push((
            "word/numbering.xml".to_owned(),
            numbering.as_bytes().to_vec(),
        ));
    }
    for part in extras {
        ct.push_str(&format!(
            r#"<Override PartName="/{}" ContentType="{}"/>"#,
            part.part_path, part.content_type
        ));
        doc_rels.push_str(&format!(
            r#"<Relationship Id="{}" Type="{}" Target="{}"/>"#,
            part.rel_id, part.rel_type, part.target
        ));
        extra_entries.push((part.part_path.to_owned(), part.xml.as_bytes().to_vec()));
    }
    ct.push_str("</Types>");
    doc_rels.push_str("</Relationships>");

    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );

    let mut entries: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), ct.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes().to_vec()),
        (
            "word/settings.xml".to_owned(),
            settings_xml.as_bytes().to_vec(),
        ),
    ];
    entries.extend(extra_entries);
    let borrowed: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open test docx")
        .0
}

pub(crate) fn bundled_measurer() -> rocx_fonts::ShapedTextMeasurer {
    let reg = std::sync::Arc::new(rocx_fonts::FontRegistry::new(
        rocx_fonts::DiscoveryMode::BundledOnly,
    ));
    rocx_fonts::ShapedTextMeasurer::new(reg)
}

pub(crate) fn collect_paragraphs(
    doc: &crate::DocumentLayout,
    page_idx: usize,
) -> Vec<&crate::ParagraphBox> {
    let mut out = Vec::new();
    for col in doc.pages[page_idx].columns.iter() {
        for blk in col.blocks.iter() {
            if let crate::BlockBox::Paragraph(p) = blk {
                out.push(p.as_ref());
            }
        }
    }
    out
}

fn assert_single_line_toc_item(toc_para: &crate::ParagraphBox, expected_right_edge: f64) {
    assert_eq!(toc_para.lines.len(), 1, "TOC item wrapped onto extra line");
    let line = &toc_para.lines[0];
    assert_eq!(line.tab_leaders.len(), 1);
    assert_eq!(line.tab_leaders[0].leader, crate::TabStopLeader::Dot);
    assert_eq!(line.runs.len(), 2);
    assert_eq!(line.runs[0].kind, crate::PositionedRunKind::FieldResult);
    assert_eq!(line.runs[0].glyphs.len(), 9);
    let pg_run = &line.runs[1];
    assert_eq!(pg_run.kind, crate::PositionedRunKind::FieldResult);
    assert_eq!(pg_run.glyphs.len(), 1);
    assert!((pg_run.x_pt + pg_run.width_pt - expected_right_edge).abs() < 1.0);
}

fn assert_caption_tof_parsing() {
    use crate::fields::FieldKind;

    let FieldKind::Toc(tof_c) = crate::fields::parse_field_instruction(r#"TOC \h \z \c "Figure""#)
    else {
        panic!("expected TOC");
    };
    assert_eq!(tof_c.caption_label.as_deref(), Some("Figure"));
    assert!(tof_c.include_caption_label_and_number);
    assert!(tof_c.hyperlinked);

    let FieldKind::Toc(tof_a) = crate::fields::parse_field_instruction(r#"TOC \h \z \a "Figure""#)
    else {
        panic!("expected TOC");
    };
    assert_eq!(tof_a.caption_label.as_deref(), Some("Figure"));
    assert!(!tof_a.include_caption_label_and_number);

    assert_eq!(
        crate::fields::parse_field_instruction(r"REF _RefFig1 \h \p"),
        FieldKind::Ref {
            bookmark: "_RefFig1".to_owned(),
            hyperlink: true,
            relative_position: true,
        }
    );
    assert_eq!(
        crate::fields::parse_field_instruction(r"PAGEREF _RefFig2 \h \p"),
        FieldKind::PageRef {
            bookmark: "_RefFig2".to_owned(),
            format: None,
            hyperlink: true,
            relative_position: true,
        }
    );
}

fn assert_caption_entries_and_tof(layout: &crate::DocumentLayout) {
    assert_eq!(layout.pages.len(), 2);
    assert_eq!(layout.caption_entries.len(), 2);
    let c0: &crate::CollectedCaptionEntry = &layout.caption_entries[0];
    let c1: &crate::CollectedCaptionEntry = &layout.caption_entries[1];
    assert_eq!(c0.label, "Figure");
    assert_eq!(c0.seq_value, 1);
    assert_eq!(c0.page_index, 0);
    assert_eq!(c0.page_number, "1");
    assert_eq!(c0.bookmark.as_deref(), Some("_RefFig1"));
    assert_eq!(c1.seq_value, 2);
    assert_eq!(c1.page_index, 1);
    assert_eq!(c1.page_number, "2");

    let p0_paras = collect_paragraphs(layout, 0);
    assert!(p0_paras.len() >= 4);
    assert_eq!(
        p0_paras[0].lines[0].runs[0]
            .hyperlink_target
            .as_deref()
            .map(String::as_str),
        Some("#_RefFig1")
    );
    assert_eq!(
        p0_paras[1].lines[0].runs[0]
            .hyperlink_target
            .as_deref()
            .map(String::as_str),
        Some("#_RefFig2")
    );
    assert_eq!(p0_paras[0].style_id.as_deref(), Some("TableOfFigures"));
    assert_eq!(
        p0_paras[0].lines[0].tab_leaders[0].leader,
        crate::TabStopLeader::Dot
    );
    assert_eq!(
        p0_paras[0].lines[0].runs[0].glyphs.len(),
        "Figure 1: Overview".len()
    );
    assert_eq!(
        p0_paras[1].lines[0].runs[0].glyphs.len(),
        "Figure 2: Pipeline".len()
    );
}

fn assert_caption_ref_positions(layout: &crate::DocumentLayout) {
    let p0_paras = collect_paragraphs(layout, 0);
    let p0_ref_links: Vec<&str> = p0_paras[2].lines[0]
        .runs
        .iter()
        .filter_map(|r| r.hyperlink_target.as_deref().map(String::as_str))
        .collect();
    assert_eq!(p0_ref_links, vec!["#_RefFig2", "#_RefFig2"]);

    let p1_paras = collect_paragraphs(layout, 1);
    let last_p = p1_paras.last().expect("page 1 last para");
    let p1_ref_links: Vec<&str> = last_p.lines[0]
        .runs
        .iter()
        .filter_map(|r| r.hyperlink_target.as_deref().map(String::as_str))
        .collect();
    assert_eq!(p1_ref_links, vec!["#_RefFig1"]);

    let p0_field_runs: Vec<_> = p0_paras[2].lines[0]
        .runs
        .iter()
        .filter(|r| r.kind == crate::PositionedRunKind::FieldResult)
        .collect();
    assert_eq!(p0_field_runs.len(), 3);
    assert_eq!(p0_field_runs[0].glyphs.len(), "Figure 2: Pipeline".len());
    assert_eq!(p0_field_runs[1].glyphs.len(), "2".len());
    assert_eq!(p0_field_runs[2].glyphs.len(), "below".len());

    let p1_field_runs: Vec<_> = last_p.lines[0]
        .runs
        .iter()
        .filter(|r| r.kind == crate::PositionedRunKind::FieldResult)
        .collect();
    assert_eq!(p1_field_runs.len(), 1);
    assert_eq!(p1_field_runs[0].glyphs.len(), "above".len());
    assert_ne!(
        p0_field_runs[2].glyphs[0].glyph_id,
        p1_field_runs[0].glyphs[0].glyph_id
    );
}

mod captions_table_figures;
mod compat_rules_classify;
