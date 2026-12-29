use std::sync::Arc;

use rocx_contracts::{MarkupViewMode, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{LayoutOptions, layout_document_full};
use rocx_paint_ir::{DisplayCommand, PaintOptions, paint_document_layout};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
    OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, WML_NS,
    write_zip_deterministic,
};

fn build_comment_test_pkg(with_comments: bool) -> OoxmlPackage {
    let ct_comments = if with_comments {
        r#"<Override PartName="/word/comments.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"/>"#
    } else {
        ""
    };
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="{OPC_CONTENT_TYPES_NS}">
  <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
  <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
  {ct_comments}
</Types>"#
    );
    let rels_extra = if with_comments {
        r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="comments.xml"/>"#
    } else {
        ""
    };
    let rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
  {rels_extra}
</Relationships>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>
</Relationships>"#
    );
    let body = if with_comments {
        r#"<w:p>
             <w:commentRangeStart w:id="1"/>
             <w:r><w:t>First commented paragraph.</w:t></w:r>
             <w:commentRangeEnd w:id="1"/>
             <w:r><w:commentReference w:id="1"/></w:r>
           </w:p>
           <w:p>
             <w:commentRangeStart w:id="2"/>
             <w:r><w:t>Second commented paragraph right below.</w:t></w:r>
             <w:commentRangeEnd w:id="2"/>
             <w:r><w:commentReference w:id="2"/></w:r>
           </w:p>"#
    } else {
        r#"<w:p><w:r><w:t>Plain document without comments.</w:t></w:r></w:p>"#
    };
    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    {body}
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="{WML_NS}">
  <w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>
</w:styles>"#
    );
    let comments = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:comments xmlns:w="{WML_NS}">
  <w:comment w:id="1" w:author="Alice" w:initials="AL" w:date="2026-01-01T10:00:00Z">
    <w:p><w:r><w:t>First review comment with enough words to wrap nicely inside a right margin balloon.</w:t></w:r></w:p>
  </w:comment>
  <w:comment w:id="2" w:author="Bob" w:initials="BO" w:date="2026-01-01T11:00:00Z">
    <w:p><w:r><w:t>Second short comment.</w:t></w:r></w:p>
  </w:comment>
</w:comments>"#
    );

    let mut entries: Vec<(String, &[u8])> = vec![
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/_rels/document.xml.rels".to_owned(), rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
    ];
    if with_comments {
        entries.push(("word/comments.xml".to_owned(), comments.as_bytes()));
    }
    let bytes = write_zip_deterministic(&entries).expect("zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open")
        .0
}

#[test]
fn comment_balloons_scale_page_and_paint_non_overlapping_right_margin_cards() {
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let pkg = build_comment_test_pkg(true);

    let layout = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            ..LayoutOptions::default()
        },
    )
    .expect("layout");
    assert_eq!(layout.pages[0].comment_balloons.len(), 2);

    // Default PaintOptions must keep show_comment_balloons = false (zero transform scale).
    let off = paint_document_layout(
        &layout,
        &pkg,
        &fonts,
        &PaintOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            show_comment_highlights: true,
            ..PaintOptions::default()
        },
    )
    .expect("paint off");
    let off_scales = off[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PushTransform(a) if a.as_coeffs()[0] < 0.99))
        .count();
    assert_eq!(
        off_scales, 0,
        "interactive canvas default must not shrink page for balloons"
    );

    // Enabled show_comment_balloons scales content and renders margin divider, connectors, cards, and text.
    let on = paint_document_layout(
        &layout,
        &pkg,
        &fonts,
        &PaintOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            show_comment_highlights: true,
            show_comment_balloons: true,
            ..PaintOptions::default()
        },
    )
    .expect("paint on");
    let cmds = &on[0].commands;
    let has_scale = cmds.iter().any(
        |c| matches!(c, DisplayCommand::PushTransform(a) if (a.as_coeffs()[0] - 0.76).abs() < 0.05),
    );
    assert!(has_scale, "expected uniform markup page scale transform");

    let has_connector = cmds
        .iter()
        .any(|c| matches!(c, DisplayCommand::StrokePathStyled { .. }));
    assert!(
        has_connector,
        "expected dashed connector line for comment balloon"
    );

    let balloon_cards: Vec<rocx_paint_ir::kurbo::Rect> = cmds
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::StrokeRect { rect, .. } if rect.x0 > 450.0 && rect.height() > 15.0 => {
                Some(*rect)
            }
            _ => None,
        })
        .collect();
    assert_eq!(balloon_cards.len(), 2, "expected 2 margin balloon frames");
    assert!(
        balloon_cards[1].y0 >= balloon_cards[0].y1 + 3.0,
        "second balloon {:?} overlapped first {:?}",
        balloon_cards[1],
        balloon_cards[0]
    );
}

#[test]
fn show_comment_balloons_is_noop_when_document_has_no_comments() {
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let pkg = build_comment_test_pkg(false);
    let layout = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            ..LayoutOptions::default()
        },
    )
    .expect("layout");
    assert!(layout.pages[0].comment_balloons.is_empty());

    let no_balloons = paint_document_layout(
        &layout,
        &pkg,
        &fonts,
        &PaintOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            show_comment_balloons: false,
            ..PaintOptions::default()
        },
    )
    .unwrap();
    let with_flag = paint_document_layout(
        &layout,
        &pkg,
        &fonts,
        &PaintOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            show_comment_balloons: true,
            ..PaintOptions::default()
        },
    )
    .unwrap();
    assert_eq!(no_balloons[0].content_hash(), with_flag[0].content_hash());
}

#[test]
fn rich_comment_balloons_layout_and_paint_lists_formatting_hyperlinks_tasks_and_header_anchor() {
    use rocx_store::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_COMMENTS_EXTENSIBLE,
        CONTENT_TYPE_COMMENTS_IDS, CONTENT_TYPE_HEADER, CONTENT_TYPE_PEOPLE, REL_TYPE_COMMENTS,
        REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_COMMENTS_IDS,
        REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_PEOPLE, RELS_NS, W14_NS, W15_NS, W16CEX_NS,
        W16CID_NS,
    };

    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="{OPC_CONTENT_TYPES_NS}">
  <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
  <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
  <Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>
  <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
  <Override PartName="/word/commentsExtended.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENDED}"/>
  <Override PartName="/word/commentsIds.xml" ContentType="{CONTENT_TYPE_COMMENTS_IDS}"/>
  <Override PartName="/word/commentsExtensible.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENSIBLE}"/>
  <Override PartName="/word/people.xml" ContentType="{CONTENT_TYPE_PEOPLE}"/>
</Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>
</Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
  <Relationship Id="rId2" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>
  <Relationship Id="rId3" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
  <Relationship Id="rId4" Type="{REL_TYPE_COMMENTS_EXTENDED}" Target="commentsExtended.xml"/>
  <Relationship Id="rId5" Type="{REL_TYPE_COMMENTS_IDS}" Target="commentsIds.xml"/>
  <Relationship Id="rId6" Type="{REL_TYPE_COMMENTS_EXTENSIBLE}" Target="commentsExtensible.xml"/>
  <Relationship Id="rId7" Type="{REL_TYPE_PEOPLE}" Target="people.xml"/>
</Relationships>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
  <w:body>
    <w:p>
      <w:commentRangeStart w:id="1"/>
      <w:r><w:t>Rich body text</w:t></w:r>
      <w:commentRangeEnd w:id="1"/>
      <w:r><w:commentReference w:id="1"/></w:r>
    </w:p>
    <w:sectPr>
      <w:headerReference w:type="default" r:id="rId2"/>
      <w:pgSz w:w="12240" w:h="15840"/>
    </w:sectPr>
  </w:body>
</w:document>"#
    );
    let hdr_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:hdr xmlns:w="{WML_NS}">
  <w:p>
    <w:commentRangeStart w:id="2"/>
    <w:r><w:t>Header comment target</w:t></w:r>
    <w:commentRangeEnd w:id="2"/>
    <w:r><w:commentReference w:id="2"/></w:r>
  </w:p>
</w:hdr>"#
    );
    let styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="{WML_NS}">
  <w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>
</w:styles>"#
    );
    let comments = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:r="{RELS_NS}">
  <w:comment w:id="1" w:author="Alice" w:initials="A" w:date="2026-12-01T10:00:00Z">
    <w:p w14:paraId="00000011">
      <w:r><w:rPr><w:b/><w:i/><w:u w:val="single"/><w:color w:val="C02020"/></w:rPr><w:t xml:space="preserve">Bold italic </w:t></w:r>
      <w:hyperlink r:id="rIdExt1"><w:r><w:t>SpecLink</w:t></w:r></w:hyperlink>
    </w:p>
    <w:p w14:paraId="00000012">
      <w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
      <w:r><w:t>Bullet item one</w:t></w:r>
    </w:p>
  </w:comment>
  <w:comment w:id="2" w:author="Bob" w:initials="B" w:date="2026-12-01T10:05:00Z">
    <w:p w14:paraId="00000022"><w:r><w:t>Header note</w:t></w:r></w:p>
  </w:comment>
</w:comments>"#
    );
    let comments_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rIdExt1" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org/spec" TargetMode="External"/>
</Relationships>"#
    );
    let comments_ext = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w15:commentsEx xmlns:w15="{W15_NS}">
  <w15:commentEx w15:paraId="00000012" w15:done="0"/>
  <w15:commentEx w15:paraId="00000022" w15:done="0"/>
</w15:commentsEx>"#
    );
    let comments_ids = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w16cid:commentsIds xmlns:w16cid="{W16CID_NS}">
  <w16cid:commentId w16cid:paraId="00000012" w16cid:durableId="11223344"/>
  <w16cid:commentId w16cid:paraId="00000022" w16cid:durableId="55667788"/>
</w16cid:commentsIds>"#
    );
    let comments_cex = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w16cex:commentsExtensible xmlns:w16cex="{W16CEX_NS}">
  <w16cex:commentExtensible w16cex:durableId="11223344" w16cex:task="1" w16cex:done="0" w16cex:assignee="Bob">
    <w16cex:reaction w16cex:type="like" w16cex:author="Bob"/>
  </w16cex:commentExtensible>
  <w16cex:commentExtensible w16cex:durableId="55667788"/>
</w16cex:commentsExtensible>"#
    );
    let people = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w15:people xmlns:w15="{W15_NS}">
  <w15:person w15:author="Alice"/>
  <w15:person w15:author="Bob"/>
</w15:people>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/header1.xml".to_owned(), hdr_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/comments.xml".to_owned(), comments.as_bytes()),
        (
            "word/_rels/comments.xml.rels".to_owned(),
            comments_rels.as_bytes(),
        ),
        (
            "word/commentsExtended.xml".to_owned(),
            comments_ext.as_bytes(),
        ),
        ("word/commentsIds.xml".to_owned(), comments_ids.as_bytes()),
        (
            "word/commentsExtensible.xml".to_owned(),
            comments_cex.as_bytes(),
        ),
        ("word/people.xml".to_owned(), people.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            ..LayoutOptions::default()
        },
    )
    .expect("rich comment layout");
    assert_eq!(
        layout.pages[0].comment_balloons.len(),
        2,
        "expected both body rich comment and header comment balloons"
    );
    let b1 = layout.pages[0]
        .comment_balloons
        .iter()
        .find(|b| b.comment_id == "1")
        .expect("comment 1 balloon");
    assert!(
        b1.runs
            .iter()
            .any(|r| r.hyperlink_target.as_deref().map(String::as_str)
                == Some("https://example.org/spec")),
        "expected hyperlink target on rich balloon run"
    );
    assert!(
        b1.runs
            .iter()
            .filter_map(|r| r.extras.as_ref().and_then(|e| e.synthetic_text.as_deref()))
            .any(|t| t.contains("Task (Bob)")),
        "expected compact task/reaction summary line in rich balloon"
    );
    assert!(
        b1.runs
            .iter()
            .filter_map(|r| r.extras.as_ref().and_then(|e| e.synthetic_text.as_deref()))
            .any(|t| t.as_str() == "•"),
        "expected bullet list marker run in rich balloon"
    );
    assert!(
        b1.runs.iter().any(|r| {
            r.extras
                .as_ref()
                .and_then(|e| e.synthetic_text.as_deref())
                .is_some_and(|t| t.contains("Bold italic"))
                && r.underline != rocx_layout::UnderlineStyle::None
        }),
        "expected underline styling on formatted rich run"
    );

    let (lists, semantics) = rocx_paint_ir::paint_document_layout_with_semantics(
        &layout,
        &pkg,
        &fonts,
        &PaintOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            show_comment_balloons: true,
            ..PaintOptions::default()
        },
    )
    .expect("paint rich balloons with semantics");
    assert!(
        semantics[0]
            .links
            .iter()
            .any(|link| link.target.as_ref() == "https://example.org/spec"),
        "expected painted semantic hyperlink hitbox for comment balloon URL"
    );
    assert!(
        lists[0].commands.iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePath { path, .. }
                if rocx_paint_ir::kurbo::Shape::bounding_box(path).x0 > 450.0
                    && rocx_paint_ir::kurbo::Shape::bounding_box(path).height() < 2.0
        )),
        "expected painted underline decoration inside rich balloon"
    );
}
