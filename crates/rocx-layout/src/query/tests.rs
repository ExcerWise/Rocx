use kurbo::Point;
use rocx_contracts::{NodeId, PartId};
use rocx_store::{
    CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, WML_NS,
};

use super::{CaretPosition, HitTestScope, caret_at, hit_test, selection_rects};
use crate::line_break::{LayoutOptions, layout_document_full};
use crate::tests::{ExtraTestPart, build_test_pkg_extra, bundled_measurer, collect_paragraphs};

#[test]
fn hit_test_caret_and_selection_cover_zones_tables_rtl_and_edge_clamping() {
    let header_xml =
        format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>HdrTitle</w:t></w:r></w:p></w:hdr>"#);
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>FootNoteBody</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                <w:p><w:r><w:t>First line</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>שלום</w:t></w:r></w:p>
                <w:p/>
                <w:tbl><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>CellText</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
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
                part_path: "word/header1.xml",
                content_type: CONTENT_TYPE_HEADER,
                rel_id: "rIdHdr",
                rel_type: REL_TYPE_HEADER,
                target: "header1.xml",
                xml: &header_xml,
            },
            ExtraTestPart {
                part_path: "word/footnotes.xml",
                content_type: CONTENT_TYPE_FOOTNOTES,
                rel_id: "rIdFn",
                rel_type: REL_TYPE_FOOTNOTES,
                target: "footnotes.xml",
                xml: &footnotes_xml,
            },
        ],
    );
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let paras = collect_paragraphs(&layout, 0);
    let p0 = paras[0];
    let p_rtl = paras[1];
    let p_empty = paras[2];

    let pos_start = CaretPosition {
        part_id: p0.part_id.clone(),
        paragraph_id: p0.paragraph_id,
        utf16_offset: 0,
    };
    let pos_clamped = CaretPosition {
        part_id: p0.part_id.clone(),
        paragraph_id: p0.paragraph_id,
        utf16_offset: 999,
    };
    let c0 = caret_at(&layout, &pos_start).expect("start caret");
    let c1 = caret_at(&layout, &pos_clamped).expect("clamped end caret");
    assert!(c1.x_pt > c0.x_pt);

    let c_empty = caret_at(
        &layout,
        &CaretPosition {
            part_id: p_empty.part_id.clone(),
            paragraph_id: p_empty.paragraph_id,
            utf16_offset: 0,
        },
    )
    .expect("empty para caret");
    assert!(c_empty.height_pt > 0.0);

    let c_rtl = caret_at(
        &layout,
        &CaretPosition {
            part_id: p_rtl.part_id.clone(),
            paragraph_id: p_rtl.paragraph_id,
            utf16_offset: 1,
        },
    )
    .expect("rtl caret");
    assert!(c_rtl.is_rtl);

    assert!(
        caret_at(
            &layout,
            &CaretPosition {
                part_id: PartId::new("word/document.xml").expect("part"),
                paragraph_id: NodeId(999_999),
                utf16_offset: 0,
            }
        )
        .is_none()
    );

    assert!(hit_test(&layout, 99, Point::new(100.0, 100.0), HitTestScope::Body).is_none());
    let hdr = &layout.pages[0].headers[0];
    let hit_hdr =
        hit_test(&layout, 0, hdr.rect.center(), HitTestScope::HeaderFooter).expect("header hit");
    assert_eq!(hit_hdr.position.part_id, hdr.part_id);
    assert!(hit_test(&layout, 0, hdr.rect.center(), HitTestScope::Notes).is_none());
    let fn_blk = match &layout.pages[0].footnotes[0] {
        crate::model::BlockBox::Paragraph(p) => p,
        _ => panic!("expected fn para"),
    };
    let hit_fn =
        hit_test(&layout, 0, fn_blk.rect.center(), HitTestScope::Notes).expect("footnote hit");
    assert_eq!(hit_fn.position.paragraph_id, fn_blk.paragraph_id);
    assert!(hit_test(&layout, 0, Point::new(10.0, 10.0), HitTestScope::All).is_some());

    let fwd = selection_rects(&layout, &pos_start, &pos_clamped);
    let rev = selection_rects(&layout, &pos_clamped, &pos_start);
    assert_eq!(fwd, rev);
    assert!(!fwd.is_empty());
    assert!(selection_rects(&layout, &pos_start, &pos_start).is_empty());

    let hdr_pos = CaretPosition {
        part_id: hdr.part_id.clone(),
        paragraph_id: hit_hdr.position.paragraph_id,
        utf16_offset: 0,
    };
    assert!(selection_rects(&layout, &pos_start, &hdr_pos).is_empty());
    assert!(layout.has_tables());
    assert_eq!(
        layout.page_indices_for_paragraph(pos_start.paragraph_id),
        &[0]
    );
    assert!(
        layout
            .page_indices_for_paragraph(NodeId(999_999))
            .is_empty()
    );
}
