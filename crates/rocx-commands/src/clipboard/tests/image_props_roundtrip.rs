use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use rocx_contracts::{ImageColorMode, ImageEffectsSpec, NodeId};
use rocx_layout::CaretPosition;
use rocx_store::ops::find_element_in_part;
use rocx_store::{
    DrawingAnchorSpec, DrawingCrop, DrawingPositionSpec, DrawingWrap, DrawingWrapText,
    HorizontalAlign, HorizontalPlacement, HorizontalRelativeFrom, NodeKind, OoxmlProperty,
    StoryScope, TransactionOptions, TreeDocOp, VerticalAlign, VerticalPlacement,
    VerticalRelativeFrom,
};

use super::super::image_props::{ClipImageProps, extract_ooxml_drawing_props};
use super::{
    ClipboardPayload, PasteMode, TINY_PNG_BYTES, blank_session, body_para_ids,
    export_selection_to_clipboard, import_clipboard_payload,
};
use crate::selection::DocumentSelection;
use crate::session::EditorSession;

fn select_drawing(session: &mut EditorSession, para_id: NodeId, offset: u32, drawing_id: NodeId) {
    let part_id = session.package().main_part_id().clone();
    let mut sel = DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id,
            paragraph_id: para_id,
            utf16_offset: offset,
        },
    );
    sel.set_selected_drawing(Some(drawing_id));
    session.set_selection(sel).expect("select drawing");
}

fn first_drawing_id(session: &EditorSession) -> NodeId {
    *session
        .store()
        .body()
        .index()
        .drawings()
        .first()
        .expect("drawing present")
}

fn insert_drawing(
    session: &mut EditorSession,
    para_id: NodeId,
    offset: usize,
    anchor: Option<DrawingAnchorSpec>,
    name: &str,
    alt_text: Option<&str>,
) -> NodeId {
    let change = session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertDrawing {
                paragraph_id: para_id,
                offset,
                width_emu: 1_200_000,
                height_emu: 600_000,
                content_type: "image/png".to_owned(),
                bytes: TINY_PNG_BYTES.to_vec(),
                name: name.to_owned(),
                alt_text: alt_text.map(ToOwned::to_owned),
                anchor,
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert drawing");
    let part = session.package().main_part();
    change
        .created_nodes
        .iter()
        .copied()
        .find(|&id| find_element_in_part(part, id).is_some_and(|e| e.kind == NodeKind::Drawing))
        .expect("drawing node id")
}

fn read_props(session: &EditorSession, drawing_id: NodeId) -> ClipImageProps {
    let pkg = session.package();
    let part_id = pkg.main_part_id();
    let elem = find_element_in_part(pkg.main_part(), drawing_id).expect("drawing element");
    extract_ooxml_drawing_props(pkg, part_id, elem)
}

fn para_jc(session: &EditorSession, para_id: NodeId) -> Option<String> {
    let elem = find_element_in_part(session.package().main_part(), para_id).expect("paragraph");
    crate::commands::formatting::extract_paragraph_d8(elem)
        .into_iter()
        .find(|p| p.local_name == "jc")
        .and_then(|p| p.attributes.get("val").cloned())
}

#[test]
fn anchored_image_full_props_roundtrip_and_single_undo() {
    let mut src = blank_session();
    let p0 = body_para_ids(&src)[0];
    let poly = vec![(0, 0), (10_800, 0), (21_600, 21_600), (0, 21_600), (0, 0)];
    let anchor = DrawingAnchorSpec {
        position: DrawingPositionSpec {
            relative_from_h: HorizontalRelativeFrom::Page,
            horizontal: HorizontalPlacement::OffsetEmu(-45_720),
            relative_from_v: VerticalRelativeFrom::Margin,
            vertical: VerticalPlacement::Align(VerticalAlign::Center),
        },
        wrap: DrawingWrap::Tight {
            wrap_text: DrawingWrapText::Left,
            polygon: Some(poly.clone()),
        },
        behind_doc: true,
        allow_overlap: false,
    };
    let did = insert_drawing(
        &mut src,
        p0,
        0,
        Some(anchor.clone()),
        "HeroBanner",
        Some("Banner description"),
    );
    let crop = DrawingCrop {
        left: 10_000,
        top: 5_000,
        right: 15_000,
        bottom: 20_000,
    };
    let fx = ImageEffectsSpec {
        color_mode: ImageColorMode::Sepia,
        brightness: 15,
        contrast: -10,
        saturation: 25,
        gamma: 1.4,
        red_offset: 12,
        green_offset: -5,
        blue_offset: 8,
        ..ImageEffectsSpec::default()
    };
    src.transact_story(
        StoryScope::Body,
        [
            TreeDocOp::CropDrawing {
                drawing_id: did,
                crop,
            },
            TreeDocOp::TransformDrawing {
                drawing_id: did,
                rotation_60k: Some(5_400_000),
                flip_h: Some(true),
                flip_v: Some(true),
            },
            TreeDocOp::SetDrawingOpacity {
                drawing_id: did,
                opacity_pct_1000: 65_000,
            },
            TreeDocOp::SetDrawingEffects {
                drawing_id: did,
                effects: fx,
            },
            TreeDocOp::SetDrawingMetadata {
                drawing_id: did,
                name: None,
                alt_text: None,
                title: Some(Some("Hero Title".to_owned())),
                hyperlink: Some(Some("https://example.org/docs".to_owned())),
                decorative: Some(true),
            },
        ],
        TransactionOptions::interactive(),
    )
    .expect("apply image props");

    select_drawing(&mut src, p0, 0, did);
    let payload = export_selection_to_clipboard(&src).expect("export drawing");
    let xml = payload.ooxml_fragment.as_deref().expect("ooxml fragment");
    assert!(xml.contains("<wp:anchor"));
    assert!(xml.contains("behindDoc=\"1\""));
    assert!(xml.contains("allowOverlap=\"0\""));
    assert!(xml.contains("<wp:wrapTight"));
    assert!(xml.contains("<wp:wrapPolygon"));
    assert!(xml.contains("<a:srcRect"));
    assert!(xml.contains("<a:alphaModFix amt=\"65000\""));
    assert!(xml.contains("title=\"Hero Title\""));
    assert!(xml.contains("adec:decorative"));

    let mut dst = blank_session();
    let rev0 = dst.store().revision();
    import_clipboard_payload(&mut dst, &payload, PasteMode::KeepSourceFormatting)
        .expect("paste anchored drawing");
    let pasted_id = first_drawing_id(&dst);
    let props = read_props(&dst, pasted_id);
    assert_eq!(props.anchor, Some(anchor));
    assert_eq!(props.crop, Some(crop));
    assert_eq!(props.rotation_60k, Some(5_400_000));
    assert!(props.flip_h);
    assert!(props.flip_v);
    assert_eq!(props.opacity_pct_1000, Some(65_000));
    assert_eq!(props.effects, Some(fx));
    assert_eq!(props.title.as_deref(), Some("Hero Title"));
    assert!(props.decorative);
    assert_eq!(props.hyperlink.as_deref(), Some("https://example.org/docs"));

    dst.undo().expect("single undo reverses entire paste");
    assert!(dst.store().body().index().drawings().is_empty());
    assert_ne!(dst.store().revision(), rev0);
}

#[test]
fn wrap_variants_align_and_color_modes_roundtrip() {
    let cases = [
        (
            DrawingWrap::TopAndBottom,
            HorizontalPlacement::Align(HorizontalAlign::Right),
            VerticalPlacement::OffsetEmu(914_400),
            ImageEffectsSpec {
                color_mode: ImageColorMode::Grayscale,
                ..ImageEffectsSpec::default()
            },
        ),
        (
            DrawingWrap::Square {
                wrap_text: DrawingWrapText::Largest,
            },
            HorizontalPlacement::Align(HorizontalAlign::Center),
            VerticalPlacement::Align(VerticalAlign::Bottom),
            ImageEffectsSpec {
                color_mode: ImageColorMode::BlackWhite,
                bilevel_threshold: 160,
                ..ImageEffectsSpec::default()
            },
        ),
        (
            DrawingWrap::Through {
                wrap_text: DrawingWrapText::Right,
                polygon: Some(vec![(0, 0), (10_000, 5_000), (0, 20_000)]),
            },
            HorizontalPlacement::OffsetEmu(123_456),
            VerticalPlacement::OffsetEmu(-22_000),
            ImageEffectsSpec {
                color_mode: ImageColorMode::Washout,
                ..ImageEffectsSpec::default()
            },
        ),
        (
            DrawingWrap::None,
            HorizontalPlacement::Align(HorizontalAlign::Inside),
            VerticalPlacement::Align(VerticalAlign::Top),
            ImageEffectsSpec {
                color_mode: ImageColorMode::Invert,
                ..ImageEffectsSpec::default()
            },
        ),
    ];

    for (wrap, h_place, v_place, fx) in cases {
        let mut src = blank_session();
        let p0 = body_para_ids(&src)[0];
        let anchor = DrawingAnchorSpec {
            position: DrawingPositionSpec {
                relative_from_h: HorizontalRelativeFrom::Column,
                horizontal: h_place,
                relative_from_v: VerticalRelativeFrom::Paragraph,
                vertical: v_place,
            },
            wrap: wrap.clone(),
            behind_doc: false,
            allow_overlap: true,
        };
        let did = insert_drawing(&mut src, p0, 0, Some(anchor.clone()), "CasePic", None);
        src.transact_story(
            StoryScope::Body,
            [TreeDocOp::SetDrawingEffects {
                drawing_id: did,
                effects: fx,
            }],
            TransactionOptions::interactive(),
        )
        .expect("set effects");
        select_drawing(&mut src, p0, 0, did);
        let payload = export_selection_to_clipboard(&src).expect("export");

        let mut dst = blank_session();
        import_clipboard_payload(&mut dst, &payload, PasteMode::KeepSourceFormatting)
            .expect("paste");
        let props = read_props(&dst, first_drawing_id(&dst));
        assert_eq!(props.anchor, Some(anchor));
        assert_eq!(props.effects, Some(fx));
    }
}

#[test]
fn inline_image_jc_alignment_rules_and_html_fallback() {
    let mut src = blank_session();
    let p0 = body_para_ids(&src)[0];
    src.transact_story(
        StoryScope::Body,
        [TreeDocOp::SetParagraphProperties {
            paragraph_id: p0,
            properties: vec![OoxmlProperty::val("jc", "center")],
            suppress_line_numbers: None,
            suppress_auto_hyphens: None,
        }],
        TransactionOptions::interactive(),
    )
    .expect("center source paragraph");
    let did = insert_drawing(&mut src, p0, 0, None, "CenteredPic", None);
    select_drawing(&mut src, p0, 0, did);
    let payload = export_selection_to_clipboard(&src).expect("export centered inline image");
    assert!(
        payload
            .ooxml_fragment
            .as_deref()
            .unwrap()
            .contains("w:jc w:val=\"center\"")
    );

    // 1. KeepSourceFormatting into empty paragraph copies jc.
    let mut dst_empty = blank_session();
    let dst_p0 = body_para_ids(&dst_empty)[0];
    import_clipboard_payload(&mut dst_empty, &payload, PasteMode::KeepSourceFormatting)
        .expect("paste into empty");
    assert_eq!(para_jc(&dst_empty, dst_p0).as_deref(), Some("center"));

    // 2. MergeFormatting does not overwrite destination jc.
    let mut dst_merge = blank_session();
    let merge_p0 = body_para_ids(&dst_merge)[0];
    import_clipboard_payload(&mut dst_merge, &payload, PasteMode::MergeFormatting)
        .expect("merge paste");
    assert_eq!(para_jc(&dst_merge, merge_p0), None);

    // 3. KeepSourceFormatting into non-empty paragraph does not overwrite destination jc.
    let mut dst_text = blank_session();
    let text_p0 = body_para_ids(&dst_text)[0];
    dst_text
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: text_p0,
                offset: 0,
                text: "Hello".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert text");
    import_clipboard_payload(&mut dst_text, &payload, PasteMode::KeepSourceFormatting)
        .expect("paste into non-empty");
    assert_eq!(para_jc(&dst_text, text_p0), None);

    // 4. HTML-only fallback with text-align:center preserves jc.
    let html_only = ClipboardPayload {
        word_html: payload.word_html.clone(),
        ..Default::default()
    };
    let mut dst_html = blank_session();
    let html_p0 = body_para_ids(&dst_html)[0];
    import_clipboard_payload(&mut dst_html, &html_only, PasteMode::KeepSourceFormatting)
        .expect("paste html fallback");
    assert_eq!(para_jc(&dst_html, html_p0).as_deref(), Some("center"));

    // 5. Anchored image must NOT copy enclosing paragraph jc.
    let mut src_anc = blank_session();
    let ap0 = body_para_ids(&src_anc)[0];
    src_anc
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetParagraphProperties {
                paragraph_id: ap0,
                properties: vec![OoxmlProperty::val("jc", "right")],
                suppress_line_numbers: None,
                suppress_auto_hyphens: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("right align para");
    let anc = DrawingAnchorSpec {
        position: DrawingPositionSpec {
            relative_from_h: HorizontalRelativeFrom::Page,
            horizontal: HorizontalPlacement::OffsetEmu(100_000),
            relative_from_v: VerticalRelativeFrom::Page,
            vertical: VerticalPlacement::OffsetEmu(200_000),
        },
        wrap: DrawingWrap::Square {
            wrap_text: DrawingWrapText::BothSides,
        },
        behind_doc: false,
        allow_overlap: true,
    };
    let adid = insert_drawing(&mut src_anc, ap0, 0, Some(anc), "FloatPic", None);
    select_drawing(&mut src_anc, ap0, 0, adid);
    let anc_payload = export_selection_to_clipboard(&src_anc).expect("export anchored");
    let mut dst_anc = blank_session();
    let dst_ap0 = body_para_ids(&dst_anc)[0];
    import_clipboard_payload(&mut dst_anc, &anc_payload, PasteMode::KeepSourceFormatting)
        .expect("paste anchored");
    assert_eq!(para_jc(&dst_anc, dst_ap0), None);
}

#[test]
fn paste_over_selected_drawing_at_paragraph_end_clamps_offset() {
    let mut session = blank_session();
    let p0 = body_para_ids(&session)[0];
    let did = insert_drawing(&mut session, p0, 0, None, "First", None);
    // Caret at paragraph end (utf16_offset == 1) with drawing selected.
    select_drawing(&mut session, p0, 1, did);
    let payload = export_selection_to_clipboard(&session).expect("export");
    // Cut/paste replacement at offset 1 must not trigger OutOfBounds.
    import_clipboard_payload(&mut session, &payload, PasteMode::KeepSourceFormatting)
        .expect("replace selected drawing at paragraph end");
    assert_eq!(session.store().body().index().drawings().len(), 1);
}

#[test]
fn hostile_external_ooxml_sanitizes_link_crop_polygon_opacity_and_effects() {
    let b64 = BASE64_STANDARD.encode(TINY_PNG_BYTES);
    let xml = format!(
        "<pkg:package xmlns:pkg=\"http://schemas.microsoft.com/office/2006/xmlPackage\">\
         <pkg:part pkg:name=\"/word/document.xml\" pkg:contentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\">\
         <pkg:xmlData><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><w:body>\
         <w:p><w:r><w:drawing><wp:anchor xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" behindDoc=\"0\" allowOverlap=\"1\">\
         <wp:simplePos x=\"0\" y=\"0\"/>\
         <wp:positionH relativeFrom=\"page\"><wp:posOffset>999999999999999</wp:posOffset></wp:positionH>\
         <wp:positionV relativeFrom=\"page\"><wp:posOffset>-999999999999999</wp:posOffset></wp:positionV>\
         <wp:extent cx=\"914400\" cy=\"914400\"/>\
         <wp:wrapTight wrapText=\"bothSides\"><wp:wrapPolygon edited=\"0\"><wp:start x=\"0\" y=\"0\"/><wp:lineTo x=\"100\" y=\"100\"/></wp:wrapPolygon></wp:wrapTight>\
         <wp:docPr id=\"1\" name=\"Evil\" title=\"OkTitle\"><a:hlinkClick xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" r:id=\"rId2\"/></wp:docPr>\
         <a:graphic xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\">\
         <pic:pic xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:nvPicPr><pic:cNvPr id=\"1\" name=\"Evil\"/><pic:cNvPicPr/></pic:nvPicPr>\
         <pic:blipFill><a:blip r:embed=\"rId1\"><a:alphaModFix amt=\"150000\"/><a:lum bright=\"999000\"/></a:blip>\
         <a:srcRect l=\"80000\" t=\"0\" r=\"80000\" b=\"0\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>\
         <pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"914400\" cy=\"914400\"/></a:xfrm></pic:spPr></pic:pic></a:graphicData></a:graphic>\
         </wp:anchor></w:drawing></w:r></w:p></w:body></w:document></pkg:xmlData></pkg:part>\
         <pkg:part pkg:name=\"/word/_rels/document.xml.rels\" pkg:contentType=\"application/vnd.openxmlformats-package.relationships+xml\">\
         <pkg:xmlData><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
         <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"media/image1.png\"/>\
         <Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink\" Target=\"javascript:alert(1)\" TargetMode=\"External\"/>\
         </Relationships></pkg:xmlData></pkg:part>\
         <pkg:part pkg:name=\"/word/media/image1.png\" pkg:contentType=\"image/png\"><pkg:binaryData>{b64}</pkg:binaryData></pkg:part>\
         </pkg:package>"
    );
    let mut dst = blank_session();
    import_clipboard_payload(
        &mut dst,
        &ClipboardPayload {
            ooxml_fragment: Some(xml),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("hostile ooxml degrades cleanly");

    let props = read_props(&dst, first_drawing_id(&dst));
    assert_eq!(props.hyperlink, None);
    assert_eq!(props.title.as_deref(), Some("OkTitle"));
    assert_eq!(props.crop, None);
    assert_eq!(props.opacity_pct_1000, None);
    let anchor = props.anchor.expect("anchor preserved");
    assert_eq!(
        anchor.position.horizontal,
        HorizontalPlacement::OffsetEmu(i64::from(i32::MAX))
    );
    assert_eq!(
        anchor.position.vertical,
        VerticalPlacement::OffsetEmu(i64::from(i32::MIN))
    );
    assert_eq!(
        anchor.wrap,
        DrawingWrap::Tight {
            wrap_text: DrawingWrapText::BothSides,
            polygon: Some(vec![
                (0, 0),
                (0, 21_600),
                (21_600, 21_600),
                (21_600, 0),
                (0, 0),
            ]),
        }
    );
    let fx = props.effects.expect("clamped bright effect kept");
    assert_eq!(fx.brightness, 100);
}

#[test]
fn range_selection_text_and_styled_image_roundtrip() {
    let mut src = blank_session();
    let p0 = body_para_ids(&src)[0];
    src.transact_story(
        StoryScope::Body,
        [TreeDocOp::InsertText {
            paragraph_id: p0,
            offset: 0,
            text: "BeforeAfter".to_owned(),
        }],
        TransactionOptions::interactive(),
    )
    .expect("insert text");
    let anchor = DrawingAnchorSpec {
        position: DrawingPositionSpec {
            relative_from_h: HorizontalRelativeFrom::Page,
            horizontal: HorizontalPlacement::OffsetEmu(91_440),
            relative_from_v: VerticalRelativeFrom::Paragraph,
            vertical: VerticalPlacement::OffsetEmu(-18_288),
        },
        wrap: DrawingWrap::Square {
            wrap_text: DrawingWrapText::Right,
        },
        behind_doc: true,
        allow_overlap: false,
    };
    let did = insert_drawing(
        &mut src,
        p0,
        6,
        Some(anchor.clone()),
        "RangePic",
        Some("Alt"),
    );
    let crop = DrawingCrop {
        left: 5_000,
        top: 10_000,
        right: 5_000,
        bottom: 10_000,
    };
    src.transact_story(
        StoryScope::Body,
        [
            TreeDocOp::CropDrawing {
                drawing_id: did,
                crop,
            },
            TreeDocOp::TransformDrawing {
                drawing_id: did,
                rotation_60k: Some(1_800_000),
                flip_h: Some(true),
                flip_v: None,
            },
            TreeDocOp::SetDrawingOpacity {
                drawing_id: did,
                opacity_pct_1000: 75_000,
            },
            TreeDocOp::SetDrawingMetadata {
                drawing_id: did,
                name: None,
                alt_text: None,
                title: Some(Some("Range Title".to_owned())),
                hyperlink: Some(Some("https://example.org/range".to_owned())),
                decorative: Some(true),
            },
        ],
        TransactionOptions::interactive(),
    )
    .expect("style drawing");

    let part_id = src.package().main_part_id().clone();
    src.set_selection(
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
                utf16_offset: 12,
            },
        )
        .expect("range selection"),
    )
    .expect("select range");

    let payload = export_selection_to_clipboard(&src).expect("export range");
    let mut dst = blank_session();
    import_clipboard_payload(&mut dst, &payload, PasteMode::KeepSourceFormatting)
        .expect("paste range");

    let dst_p0 = body_para_ids(&dst)[0];
    let text = super::body_para_text(&dst, 0);
    assert!(text.contains("Before"));
    assert!(text.contains("After"));
    let _ = dst_p0;
    let props = read_props(&dst, first_drawing_id(&dst));
    assert_eq!(props.anchor, Some(anchor));
    assert_eq!(props.crop, Some(crop));
    assert_eq!(props.rotation_60k, Some(1_800_000));
    assert!(props.flip_h);
    assert!(!props.flip_v);
    assert_eq!(props.opacity_pct_1000, Some(75_000));
    assert_eq!(props.title.as_deref(), Some("Range Title"));
    assert!(props.decorative);
    assert_eq!(
        props.hyperlink.as_deref(),
        Some("https://example.org/range")
    );
}

#[test]
fn cut_and_paste_styled_image_preserves_properties() {
    let mut session = blank_session();
    let p0 = body_para_ids(&session)[0];
    let split = session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SplitParagraph {
                paragraph_id: p0,
                offset: 0,
                tail_style_id: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("split para");
    let p1 = split
        .created_nodes
        .iter()
        .copied()
        .find(|&id| {
            id != p0
                && find_element_in_part(session.package().main_part(), id)
                    .is_some_and(|e| e.kind == NodeKind::Paragraph)
        })
        .expect("second paragraph");

    let anchor = DrawingAnchorSpec {
        position: DrawingPositionSpec {
            relative_from_h: HorizontalRelativeFrom::Margin,
            horizontal: HorizontalPlacement::Align(HorizontalAlign::Center),
            relative_from_v: VerticalRelativeFrom::Page,
            vertical: VerticalPlacement::OffsetEmu(300_000),
        },
        wrap: DrawingWrap::TopAndBottom,
        behind_doc: false,
        allow_overlap: false,
    };
    let did = insert_drawing(&mut session, p0, 0, Some(anchor.clone()), "CutPic", None);
    let fx = ImageEffectsSpec {
        color_mode: ImageColorMode::Grayscale,
        contrast: 20,
        ..ImageEffectsSpec::default()
    };
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::TransformDrawing {
                    drawing_id: did,
                    rotation_60k: Some(2_700_000),
                    flip_h: None,
                    flip_v: Some(true),
                },
                TreeDocOp::SetDrawingEffects {
                    drawing_id: did,
                    effects: fx,
                },
                TreeDocOp::SetDrawingMetadata {
                    drawing_id: did,
                    name: None,
                    alt_text: None,
                    title: Some(Some("Moved Pic".to_owned())),
                    hyperlink: None,
                    decorative: Some(false),
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("style cut pic");

    select_drawing(&mut session, p0, 0, did);
    session
        .execute_command(crate::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.cut").unwrap(),
            serde_json::json!({}),
        ))
        .expect("edit.cut drawing");
    assert!(session.store().body().index().drawings().is_empty());
    let payload = session
        .last_clipboard()
        .cloned()
        .expect("cut clipboard payload");

    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p1,
                utf16_offset: 0,
            },
        ))
        .expect("move caret to p1");
    import_clipboard_payload(&mut session, &payload, PasteMode::KeepSourceFormatting)
        .expect("paste cut drawing");

    assert_eq!(session.store().body().index().drawings().len(), 1);
    let props = read_props(&session, first_drawing_id(&session));
    assert_eq!(props.anchor, Some(anchor));
    assert_eq!(props.rotation_60k, Some(2_700_000));
    assert!(!props.flip_h);
    assert!(props.flip_v);
    assert_eq!(props.effects, Some(fx));
    assert_eq!(props.title.as_deref(), Some("Moved Pic"));
}
