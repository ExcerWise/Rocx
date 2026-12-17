use std::sync::Arc;

use rocx_layout::{BorderBox, BorderEdgeKind, RgbColor};

use super::{border_rect_to_path, looks_like_svg};

fn build_markup_test_pkg() -> rocx_store::OoxmlPackage {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS,
        CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_COMMENTS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p>
                  <w:commentRangeStart w:id="1"/>
                  <w:r><w:t xml:space="preserve">Keep </w:t></w:r>
                  <w:ins w:id="10" w:author="Alice"><w:r><w:t xml:space="preserve">added </w:t></w:r></w:ins>
                  <w:del w:id="11" w:author="Bob"><w:r><w:delText xml:space="preserve">removed </w:delText></w:r></w:del>
                  <w:moveFrom w:id="12" w:author="Alice"><w:r><w:delText xml:space="preserve">mvout </w:delText></w:r></w:moveFrom>
                  <w:moveTo w:id="13" w:author="Alice"><w:r><w:t xml:space="preserve">mvin </w:t></w:r></w:moveTo>
                  <w:r><w:rPr><w:b/><w:rPrChange w:id="14" w:author="Bob"><w:rPr/></w:rPrChange></w:rPr><w:t>styled</w:t></w:r>
                  <w:commentRangeEnd w:id="1"/>
                  <w:r><w:commentReference w:id="1"/></w:r>
                </w:p>
                <w:p>
                  <w:commentRangeStart w:id="2"/>
                  <w:r><w:t>Clean second paragraph</w:t></w:r>
                  <w:commentRangeEnd w:id="2"/>
                  <w:r><w:commentReference w:id="2"/></w:r>
                </w:p>
              </w:body>
            </w:document>"#
    );
    let comments_xml = format!(
        r#"<w:comments xmlns:w="{WML_NS}">
              <w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>First note</w:t></w:r></w:p></w:comment>
              <w:comment w:id="2" w:author="Bob"><w:p><w:r><w:t>Second note</w:t></w:r></w:p></w:comment>
            </w:comments>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
              </w:style>
            </w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdComments" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/></Relationships>"#
    );
    let entries = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
    ];
    let zip = write_zip_deterministic(&entries).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

fn assert_all_markup_page(
    page: &crate::PageDisplayList,
    sem: &crate::PagePdfSemantics,
    margin_x_limit: f64,
    alice_idx: rocx_contracts::AuthorColorIndex,
    bob_idx: rocx_contracts::AuthorColorIndex,
) {
    use crate::{
        DisplayCommand, PagePdfSemantics, StrokeDash, author_markup_color, comment_highlight_fill,
    };

    let alice_color = author_markup_color(alice_idx);
    let bob_color = author_markup_color(bob_idx);
    let cmds = &page.commands;

    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::DrawGlyphRun { color, .. }
            | DisplayCommand::DrawGlyphRunStyled { color, .. }
            if *color == alice_color
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::DrawGlyphRun { color, .. }
            | DisplayCommand::DrawGlyphRunStyled { color, .. }
            if *color == bob_color
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePathStyled { color, dash: StrokeDash::Solid, .. }
            if *color == alice_color || *color == bob_color
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePathStyled { color, dash: StrokeDash::Double, .. }
            if *color == alice_color
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePathStyled { color, dash: StrokeDash::Dotted, .. }
            if *color == bob_color
    )));

    assert!(!sem.change_bar_rects.is_empty());
    assert!(
        sem.change_bar_rects.iter().all(|r| {
            (r.width() - 2.0).abs() < 1e-6 && r.x1 <= margin_x_limit && r.height() > 0.0
        })
    );
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::FillRect { rect, .. } if sem.change_bar_rects.contains(rect)
    )));

    let active_hl = comment_highlight_fill(alice_idx, true);
    let inactive_hl = comment_highlight_fill(bob_idx, false);
    assert!(active_hl.a > inactive_hl.a);
    let first_glyph_idx = cmds
        .iter()
        .position(|c| {
            matches!(
                c,
                DisplayCommand::DrawGlyphRun { .. } | DisplayCommand::DrawGlyphRunStyled { .. }
            )
        })
        .expect("glyph command");
    let active_hl_idx = cmds
        .iter()
        .position(|c| matches!(c, DisplayCommand::FillRect { color, .. } if *color == active_hl))
        .expect("active comment highlight FillRect");
    let inactive_hl_idx = cmds
        .iter()
        .position(|c| matches!(c, DisplayCommand::FillRect { color, .. } if *color == inactive_hl))
        .expect("inactive comment highlight FillRect");
    assert!(active_hl_idx < first_glyph_idx);
    assert!(inactive_hl_idx < first_glyph_idx);
    assert!(sem.comment_anchors.iter().any(|a| a.comment_id == "1"));
    assert!(sem.comment_anchors.iter().any(|a| a.comment_id == "2"));

    let sem_json = serde_json::to_string(sem).expect("serialize PagePdfSemantics");
    let decoded_sem: PagePdfSemantics =
        serde_json::from_str(&sem_json).expect("deserialize PagePdfSemantics");
    assert_eq!(decoded_sem.comment_anchors, sem.comment_anchors);
    assert_eq!(decoded_sem.change_bar_rects, sem.change_bar_rects);
}

fn assert_simple_and_suppressed_modes(
    pkg: &rocx_store::OoxmlPackage,
    fonts: &rocx_fonts::FontRegistry,
    all_layout: &rocx_layout::DocumentLayout,
    simple_layout: &rocx_layout::DocumentLayout,
    no_layout: &rocx_layout::DocumentLayout,
    orig_layout: &rocx_layout::DocumentLayout,
) {
    use rocx_contracts::{AuthorColorIndex, MarkupViewMode};

    use crate::{
        DisplayCommand, Rgba8, author_markup_color, comment_highlight_fill,
        paint_document_layout_with_semantics,
    };

    let alice_idx = all_layout.pages[0].author_colors["Alice"];
    let bob_idx = all_layout.pages[0].author_colors["Bob"];
    let alice_color = author_markup_color(alice_idx);
    let bob_color = author_markup_color(bob_idx);
    let active_hl = comment_highlight_fill(alice_idx, true);
    let inactive_hl = comment_highlight_fill(bob_idx, false);

    let simple_opts = super::PaintOptions {
        markup_mode: MarkupViewMode::SimpleMarkup,
        show_comment_highlights: false,
        active_comment_id: None,
        ..super::PaintOptions::default()
    };
    let (simple_pages, simple_sems) =
        paint_document_layout_with_semantics(simple_layout, pkg, fonts, &simple_opts)
            .expect("paint simple markup");
    let simple_cmds = &simple_pages[0].commands;
    assert!(!simple_sems[0].change_bar_rects.is_empty());
    assert!(!simple_sems[0].comment_anchors.is_empty());
    assert!(!simple_cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePathStyled { color, .. }
            if *color == alice_color || *color == bob_color
    )));
    assert!(!simple_cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::DrawGlyphRun { color, .. }
            | DisplayCommand::DrawGlyphRunStyled { color, .. }
            if *color != Rgba8::BLACK
    )));
    assert!(!simple_cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::FillRect { color, .. } if *color == active_hl || *color == inactive_hl
    )));

    for (layout, mode) in [
        (no_layout, MarkupViewMode::NoMarkup),
        (orig_layout, MarkupViewMode::Original),
        (all_layout, MarkupViewMode::NoMarkup),
        (all_layout, MarkupViewMode::Original),
    ] {
        let opts = super::PaintOptions {
            markup_mode: mode,
            show_comment_highlights: true,
            active_comment_id: Some("1".to_owned()),
            ..super::PaintOptions::default()
        };
        let (pages, sems) = paint_document_layout_with_semantics(layout, pkg, fonts, &opts)
            .expect("paint suppressed markup mode");
        assert!(sems[0].change_bar_rects.is_empty());
        assert!(sems[0].comment_anchors.is_empty());
        assert!(!pages[0].commands.iter().any(|c| matches!(
            c,
            DisplayCommand::FillRect { color, .. }
                if *color == alice_color
                    || *color == bob_color
                    || *color == active_hl
                    || *color == inactive_hl
        )));
        assert!(!pages[0].commands.iter().any(|c| matches!(
            c,
            DisplayCommand::DrawGlyphRun { color, .. }
                | DisplayCommand::DrawGlyphRunStyled { color, .. }
                if *color != Rgba8::BLACK
        )));
    }

    assert_eq!(
        author_markup_color(AuthorColorIndex(8)),
        author_markup_color(AuthorColorIndex(0))
    );
}

mod border_rect_path;
mod paint_options_redaction;
mod painter_omml_wave;
mod paints_custom_note;
mod subdocument_card_paints;
mod visual_aids_gridlines;
