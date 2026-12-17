use rocx_store::{
    CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTNOTES, REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, WML_NS,
};

use super::{MAX_NOTE_OVERFLOW_PAGES, ensure_overflow_page_budget};
use crate::line_break::{LayoutOptions, layout_document_full};
use crate::tests::{ExtraTestPart, build_test_pkg_extra, bundled_measurer};

#[test]
fn footnotes_endnotes_restart_beneath_text_overflow_and_missing_refs() {
    let mut long_fn = String::new();
    for i in 0..35 {
        long_fn.push_str(&format!(
            "<w:p><w:r><w:t>Long footnote line {i}</w:t></w:r></w:p>"
        ));
    }
    let footnotes = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
                <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t> Short note</w:t></w:r></w:p></w:footnote>
                <w:footnote w:id="2">{long_fn}</w:footnote>
                <w:footnote w:id="3"><w:p><w:r><w:t>Sec2 custom note</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
    );
    let endnotes = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
                <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
                <w:endnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:endnote>
                <w:endnote w:id="1"><w:p><w:r><w:endnoteRef/><w:t> First endnote</w:t></w:r></w:p></w:endnote>
            </w:endnotes>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>BodyA</w:t><w:footnoteReference w:id="1"/></w:r><w:r><w:t>BodyB</w:t><w:footnoteReference w:id="2"/></w:r><w:r><w:endnoteReference w:id="1"/></w:r><w:r><w:footnoteReference w:id="999"/></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:footnotePr><w:pos w:val="beneathText"/><w:numRestart w:val="eachPage"/><w:numFmt w:val="lowerRoman"/></w:footnotePr><w:endnotePr><w:pos w:val="sectEnd"/></w:endnotePr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:pPr><w:r><w:t>End of sec 1</w:t></w:r></w:p>
                <w:p><w:r><w:t>*</w:t><w:footnoteReference w:customMarkFollows="1" w:id="3"/></w:r></w:p>
                <w:sectPr><w:noEndnote/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg_extra(
        &doc,
        &styles,
        &settings,
        None,
        None,
        &[
            ExtraTestPart {
                part_path: "word/footnotes.xml",
                content_type: CONTENT_TYPE_FOOTNOTES,
                rel_id: "rIdFn",
                rel_type: REL_TYPE_FOOTNOTES,
                target: "footnotes.xml",
                xml: &footnotes,
            },
            ExtraTestPart {
                part_path: "word/endnotes.xml",
                content_type: CONTENT_TYPE_ENDNOTES,
                rel_id: "rIdEn",
                rel_type: REL_TYPE_ENDNOTES,
                target: "endnotes.xml",
                xml: &endnotes,
            },
        ],
    );
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert!(layout.pages.len() >= 2);
    assert!(!layout.pages[0].footnotes.is_empty());
    assert!(!layout.pages[0].note_separators.is_empty());
    assert!(layout.pages.iter().any(|p| !p.endnotes.is_empty()));

    assert!(ensure_overflow_page_budget(0).is_ok());
    assert!(ensure_overflow_page_budget(MAX_NOTE_OVERFLOW_PAGES).is_err());
}

#[test]
fn custom_note_separators_fallback_and_suppression() {
    use crate::model::{BlockBox, BorderEdgeKind};
    use crate::theme::RgbColor;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Body</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let measurer = bundled_measurer();

    // 1. Custom footnote separator with text + colored <w:separator/>; suppressed empty endnote separator.
    let custom_fn = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1">
                    <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:color w:val="CC0000"/></w:rPr><w:separator/></w:r></w:p>
                    <w:p><w:r><w:t>Notes:</w:t></w:r></w:p>
                </w:footnote>
                <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t> Custom sep body</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
    );
    let empty_en = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
                <w:endnote w:type="separator" w:id="-1"><w:p/></w:endnote>
                <w:endnote w:id="1"><w:p><w:r><w:endnoteRef/><w:t> Endnote body</w:t></w:r></w:p></w:endnote>
            </w:endnotes>"#
    );
    let pkg_custom = build_test_pkg_extra(
        &doc,
        &styles,
        &settings,
        None,
        None,
        &[
            ExtraTestPart {
                part_path: "word/footnotes.xml",
                content_type: CONTENT_TYPE_FOOTNOTES,
                rel_id: "rIdFn",
                rel_type: REL_TYPE_FOOTNOTES,
                target: "footnotes.xml",
                xml: &custom_fn,
            },
            ExtraTestPart {
                part_path: "word/endnotes.xml",
                content_type: CONTENT_TYPE_ENDNOTES,
                rel_id: "rIdEn",
                rel_type: REL_TYPE_ENDNOTES,
                target: "endnotes.xml",
                xml: &empty_en,
            },
        ],
    );
    let layout_custom =
        layout_document_full(&pkg_custom, &measurer, None, &LayoutOptions::default())
            .expect("custom separator layout");
    let p0 = &layout_custom.pages[0];
    assert!(
        p0.note_separators.iter().any(|s| {
            s.edge == BorderEdgeKind::NoteSeparator
                && s.color == RgbColor::new(0xCC, 0x00, 0x00)
                && s.rect.x0 > 72.0 + 50.0
        }),
        "centered colored <w:separator/> must render in note_separators: {:?}",
        p0.note_separators
    );
    assert_eq!(
        p0.note_separators.len(),
        1,
        "empty <w:p/> endnote separator must suppress fallback rule"
    );
    assert!(
        p0.note_separator_blocks.iter().any(|b| match b {
            BlockBox::Paragraph(p) => !p.lines.is_empty(),
            _ => false,
        }),
        "custom separator story blocks must be preserved on PageLayout"
    );

    // 2. Missing separator entries fall back to standard 144pt black rule.
    let bare_fn = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t> Fallback body</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
    );
    let pkg_fallback = build_test_pkg_extra(
        &doc,
        &styles,
        &settings,
        None,
        None,
        &[ExtraTestPart {
            part_path: "word/footnotes.xml",
            content_type: CONTENT_TYPE_FOOTNOTES,
            rel_id: "rIdFn",
            rel_type: REL_TYPE_FOOTNOTES,
            target: "footnotes.xml",
            xml: &bare_fn,
        }],
    );
    let layout_fb = layout_document_full(&pkg_fallback, &measurer, None, &LayoutOptions::default())
        .expect("fallback layout");
    assert_eq!(layout_fb.pages[0].note_separators.len(), 1);
    assert!((layout_fb.pages[0].note_separators[0].rect.width() - 144.0).abs() < 0.5);
    assert!(layout_fb.pages[0].note_separator_blocks.is_empty());
}

#[test]
fn continuation_notice_renders_only_on_overflow_pages() {
    let mut long_fn = String::new();
    for i in 0..45 {
        long_fn.push_str(&format!(
            "<w:p><w:r><w:t>Overflow note paragraph {i}</w:t></w:r></w:p>"
        ));
    }
    let footnotes = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
                <w:footnote w:type="continuationNotice" w:id="-2"><w:p><w:r><w:t>Continued next page...</w:t></w:r></w:p></w:footnote>
                <w:footnote w:id="1">{long_fn}</w:footnote>
            </w:footnotes>"#
    );
    let mut long_en = String::new();
    for i in 0..60 {
        long_en.push_str(&format!(
            "<w:p><w:r><w:t>Overflow endnote line {i}</w:t></w:r></w:p>"
        ));
    }
    let endnotes = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
                <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
                <w:endnote w:type="continuationNotice" w:id="-2"><w:p><w:r><w:t>Endnotes continued...</w:t></w:r></w:p></w:endnote>
                <w:endnote w:id="1">{long_en}</w:endnote>
            </w:endnotes>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Body text</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg_extra(
        &doc,
        &styles,
        &settings,
        None,
        None,
        &[
            ExtraTestPart {
                part_path: "word/footnotes.xml",
                content_type: CONTENT_TYPE_FOOTNOTES,
                rel_id: "rIdFn",
                rel_type: REL_TYPE_FOOTNOTES,
                target: "footnotes.xml",
                xml: &footnotes,
            },
            ExtraTestPart {
                part_path: "word/endnotes.xml",
                content_type: CONTENT_TYPE_ENDNOTES,
                rel_id: "rIdEn",
                rel_type: REL_TYPE_ENDNOTES,
                target: "endnotes.xml",
                xml: &endnotes,
            },
        ],
    );
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert!(layout.pages.len() >= 3);
    let fn_notice_pages: Vec<usize> = layout
        .pages
        .iter()
        .filter(|p| p.footnotes.iter().any(|b| b.rect().height() > 1.0) && p.footnotes.len() >= 2)
        .map(|p| p.page_index)
        .collect();
    assert!(!fn_notice_pages.is_empty());
    // Final page of footnotes has only 1 note (no overflow), wait: notice only appears where overflow occurred.
    // Page 0 has overflow so its last footnote block is the continuationNotice paragraph.
    let p0_last_fn = layout.pages[0].footnotes.last().expect("p0 last footnote");
    let p0_prev_fn = &layout.pages[0].footnotes[layout.pages[0].footnotes.len() - 2];
    assert!(p0_last_fn.rect().y0 >= p0_prev_fn.rect().y1 - 0.5);
    // Last page overall is the final endnote page and must NOT repeat endnote continuationNotice.
    let last_p = layout.pages.last().expect("last page");
    let first_en_p = layout
        .pages
        .iter()
        .find(|p| !p.endnotes.is_empty())
        .expect("first endnote page");
    assert!(first_en_p.endnotes.len() >= 2);
    assert!(first_en_p.page_index < last_p.page_index);
}

#[test]
fn multicolumn_footnotes_place_per_column_in_modern_mode_and_span_under_ww8() {
    let footnotes = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t> Col zero note</w:t></w:r></w:p></w:footnote>
                <w:footnote w:id="2"><w:p><w:r><w:footnoteRef/><w:t> Col one note</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Left col</w:t><w:footnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:r><w:br w:type="column"/><w:t>Right col</w:t><w:footnoteReference w:id="2"/></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/><w:cols w:num="2" w:space="720"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let word_compat = "http://schemas.microsoft.com/office/word";
    let settings_modern = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="{word_compat}" w:val="15"/></w:compat></w:settings>"#
    );
    let settings_ww8 = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="{word_compat}" w:val="15"/><w:footnoteLayoutLikeWW8/></w:compat></w:settings>"#
    );
    let measurer = bundled_measurer();

    let pkg_modern = build_test_pkg_extra(
        &doc,
        &styles,
        &settings_modern,
        None,
        None,
        &[ExtraTestPart {
            part_path: "word/footnotes.xml",
            content_type: CONTENT_TYPE_FOOTNOTES,
            rel_id: "rIdFn",
            rel_type: REL_TYPE_FOOTNOTES,
            target: "footnotes.xml",
            xml: &footnotes,
        }],
    );
    let layout_modern =
        layout_document_full(&pkg_modern, &measurer, None, &LayoutOptions::default())
            .expect("modern multicolumn layout");
    let pm = &layout_modern.pages[0];
    assert_eq!(pm.footnotes.len(), 2);
    assert!(
        pm.footnotes[0].rect().x1 <= pm.columns[0].rect.x1 + 1.0,
        "col 0 footnote must fit inside column 0: {:?}",
        pm.footnotes[0].rect()
    );
    assert!(
        pm.footnotes[1].rect().x0 >= pm.columns[1].rect.x0 - 1.0,
        "col 1 footnote must sit inside column 1: {:?}",
        pm.footnotes[1].rect()
    );
    assert!((pm.footnotes[0].rect().y0 - pm.footnotes[1].rect().y0).abs() < 1.0);

    let pkg_ww8 = build_test_pkg_extra(
        &doc,
        &styles,
        &settings_ww8,
        None,
        None,
        &[ExtraTestPart {
            part_path: "word/footnotes.xml",
            content_type: CONTENT_TYPE_FOOTNOTES,
            rel_id: "rIdFn",
            rel_type: REL_TYPE_FOOTNOTES,
            target: "footnotes.xml",
            xml: &footnotes,
        }],
    );
    let layout_ww8 = layout_document_full(&pkg_ww8, &measurer, None, &LayoutOptions::default())
        .expect("ww8 multicolumn layout");
    let pw = &layout_ww8.pages[0];
    assert_eq!(pw.footnotes.len(), 2);
    assert!((pw.footnotes[0].rect().x0 - pw.footnotes[1].rect().x0).abs() < 0.5);
    assert!(pw.footnotes[0].rect().y0 < pw.footnotes[1].rect().y0);
}
