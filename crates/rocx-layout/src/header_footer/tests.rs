use rocx_store::{
    CONTENT_TYPE_FOOTER, CONTENT_TYPE_HEADER, DRAWINGML_NS, REL_TYPE_FOOTER, REL_TYPE_HEADER,
    RELS_NS, VML_NS, WML_NS, WP_NS, WPS_NS,
};

use super::{normalize_degrees, parse_opacity, parse_vml_color};
use crate::line_break::{LayoutOptions, layout_document_full};
use crate::model::{BlockBox, HeaderFooterRole};
use crate::tests::{ExtraTestPart, build_test_pkg_extra, bundled_measurer};
use crate::theme::RgbColor;

#[test]
fn headers_footers_variants_inheritance_dynamic_fields_and_watermark() {
    let hdr_first = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:fldSimple w:instr="PAGE"/><w:r><w:t> FirstHdr</w:t></w:r></w:p></w:hdr>"#
    );
    let hdr_even = format!(
        r#"<w:hdr xmlns:w="{WML_NS}" xmlns:v="{VML_NS}"><w:p><w:r><w:pict><v:shape id="PowerPlusWaterMarkObject1" style="position:absolute;width:120pt;height:40pt;rotation:315"><v:textpath string="CONFIDENTIAL" style="font-family:Calibri;font-size:24pt"/></v:shape></w:pict></w:r><w:r><w:t>EvenHdr</w:t></w:r></w:p></w:hdr>"#
    );
    let hdr_default = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:fldSimple w:instr="STYLEREF Heading1"/></w:p></w:hdr>"#
    );
    let ftr_default = format!(
        r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Total </w:t></w:r><w:fldSimple w:instr="NUMPAGES"/></w:p></w:ftr>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>SecOneHead</w:t></w:r></w:p>
                <w:p><w:r><w:br w:type="page"/><w:t>PageTwoEven</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:titlePg/><w:headerReference w:type="first" r:id="rIdHF"/><w:headerReference w:type="even" r:id="rIdHE"/><w:headerReference w:type="default" r:id="rIdHD"/><w:footerReference w:type="default" r:id="rIdFD"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="-720" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/></w:sectPr></w:pPr><w:r><w:t>SecOneEnd</w:t></w:r></w:p>
                <w:p><w:r><w:t>SectionTwoInherited</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:basedOn w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:evenAndOddHeaders/></w:settings>"#);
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
                rel_id: "rIdHF",
                rel_type: REL_TYPE_HEADER,
                target: "header1.xml",
                xml: &hdr_first,
            },
            ExtraTestPart {
                part_path: "word/header2.xml",
                content_type: CONTENT_TYPE_HEADER,
                rel_id: "rIdHE",
                rel_type: REL_TYPE_HEADER,
                target: "header2.xml",
                xml: &hdr_even,
            },
            ExtraTestPart {
                part_path: "word/header3.xml",
                content_type: CONTENT_TYPE_HEADER,
                rel_id: "rIdHD",
                rel_type: REL_TYPE_HEADER,
                target: "header3.xml",
                xml: &hdr_default,
            },
            ExtraTestPart {
                part_path: "word/footer1.xml",
                content_type: CONTENT_TYPE_FOOTER,
                rel_id: "rIdFD",
                rel_type: REL_TYPE_FOOTER,
                target: "footer1.xml",
                xml: &ftr_default,
            },
        ],
    );
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert!(layout.pages.len() >= 3);
    assert_eq!(
        layout.pages[0].headers[0].role,
        HeaderFooterRole::HeaderFirst
    );
    assert_eq!(
        layout.pages[1].headers[0].role,
        HeaderFooterRole::HeaderEven
    );
    assert!(!layout.pages[1].watermarks.is_empty());
    assert_eq!(
        layout.pages[2].headers[0].role,
        HeaderFooterRole::HeaderDefault
    );
    assert!(layout.pages[0].footers.is_empty());
    assert!(layout.pages[1].footers.is_empty());
    assert!(!layout.pages[2].footers.is_empty());

    assert_eq!(
        parse_vml_color("silver"),
        Some(RgbColor::new(0xC0, 0xC0, 0xC0))
    );
    assert_eq!(
        parse_vml_color("red"),
        Some(RgbColor::new(0xFF, 0x00, 0x00))
    );
    assert_eq!(parse_vml_color("unknown"), None);
    assert!((parse_opacity("50%").expect("pct") - 0.5).abs() < 1e-6);
    assert!((normalize_degrees(-45.0) - 315.0).abs() < 1e-6);
    assert_eq!(normalize_degrees(f64::NAN), 0.0);
}

#[test]
fn footer_frame_pr_places_anchor_at_page_coords_without_pushing_margin() {
    let ftr_xml = format!(
        r#"<w:ftr xmlns:w="{WML_NS}">
                <w:p><w:pPr><w:pStyle w:val="Fuzeile"/><w:framePr w:w="3788" w:hRule="auto" w:wrap="around" w:x="7939" w:y="568"/></w:pPr><w:r><w:t>Line One</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Fuzeile"/><w:framePr w:w="3788" w:hRule="auto" w:wrap="around" w:x="7939" w:y="568"/></w:pPr><w:r><w:t>Line Two</w:t></w:r></w:p>
            </w:ftr>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                <w:p><w:r><w:t>Body text</w:t></w:r></w:p>
                <w:sectPr>
                    <w:footerReference w:type="default" r:id="rIdF1"/>
                    <w:pgSz w:w="11906" w:h="16838"/>
                    <w:pgMar w:top="1440" w:right="1418" w:bottom="851" w:left="567" w:header="454" w:footer="567"/>
                </w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="20"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="Fuzeile">
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:framePr w:w="3742" w:wrap="around" w:vAnchor="page" w:hAnchor="page" w:x="7293" w:y="443"/></w:pPr>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg_extra(
        &doc,
        &styles,
        &settings,
        None,
        None,
        &[ExtraTestPart {
            part_path: "word/footer1.xml",
            content_type: CONTENT_TYPE_FOOTER,
            rel_id: "rIdF1",
            rel_type: REL_TYPE_FOOTER,
            target: "footer1.xml",
            xml: &ftr_xml,
        }],
    );
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert_eq!(layout.pages.len(), 1);
    let page = &layout.pages[0];
    assert!(
        page.footers.is_empty(),
        "framePr-only footer has no flow blocks"
    );
    assert_eq!(page.floating_anchors.len(), 1);
    let anchor = &page.floating_anchors[0];
    assert!(
        (anchor.rect.x0 - 396.95).abs() < 0.5,
        "got x0={}",
        anchor.rect.x0
    );
    assert!(
        (anchor.rect.y0 - 28.4).abs() < 0.5,
        "got y0={}",
        anchor.rect.y0
    );
    let db = anchor.drawing.as_ref().expect("frame drawing");
    assert_eq!(db.textbox_blocks.len(), 2);
}

#[test]
fn header_floating_table_uses_page_coords_and_pushes_body_top() {
    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}">
                <w:tbl>
                    <w:tblPr>
                        <w:tblpPr w:horzAnchor="page" w:vertAnchor="page" w:tblpX="1212" w:tblpY="729"/>
                        <w:tblW w:w="9615.0" w:type="dxa"/>
                    </w:tblPr>
                    <w:tblGrid><w:gridCol w:w="4000"/><w:gridCol w:w="5615"/></w:tblGrid>
                    <w:tr>
                        <w:trPr><w:trHeight w:val="1470" w:hRule="atLeast"/></w:trPr>
                        <w:tc><w:p><w:r><w:t>Logo</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>Centered Heading</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p/>
            </w:hdr>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                <w:p><w:r><w:t>Body text</w:t></w:r></w:p>
                <w:sectPr>
                    <w:headerReference w:type="default" r:id="rIdH1"/>
                    <w:pgSz w:w="11906" w:h="16838"/>
                    <w:pgMar w:top="1134" w:right="1800" w:bottom="1134" w:left="1800" w:header="720" w:footer="720"/>
                </w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial"/><w:sz w:val="20"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg_extra(
        &doc,
        &styles,
        &settings,
        None,
        None,
        &[ExtraTestPart {
            part_path: "word/header1.xml",
            content_type: CONTENT_TYPE_HEADER,
            rel_id: "rIdH1",
            rel_type: REL_TYPE_HEADER,
            target: "header1.xml",
            xml: &hdr_xml,
        }],
    );
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("hf float");
    let page = &layout.pages[0];
    assert_eq!(page.headers.len(), 1);
    let tbl_blk = page.headers[0]
        .blocks
        .iter()
        .find_map(|b| match b {
            crate::model::BlockBox::Table(t) => Some(t),
            _ => None,
        })
        .expect("floating header table block");
    assert!(
        (tbl_blk.rect.x0 - 60.6).abs() < 0.5,
        "page-anchored floating header table must be at x=60.6pt (not margin-shifted 150.6pt), got {}",
        tbl_blk.rect.x0
    );
    assert!(
        (tbl_blk.rect.y0 - 36.45).abs() < 0.5,
        "page-anchored floating header table must be at y=36.45pt, got {}",
        tbl_blk.rect.y0
    );
    let body_y0 = page.columns[0].blocks[0].rect().y0;
    assert!(
        body_y0 >= tbl_blk.rect.y1 - 0.5,
        "body top ({body_y0}) must clear floating header table bottom ({})",
        tbl_blk.rect.y1
    );
}

#[test]
fn header_wrap_top_and_bottom_pushes_header_flow_below_logo_while_wrap_none_does_not() {
    let wp_ns = rocx_store::WP_NS;
    let a_ns = rocx_store::DRAWINGML_NS;
    let run_case = |wrap_tag: &str| {
        let hdr_xml = format!(
            r#"<w:hdr xmlns:w="{WML_NS}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}">
                    <w:p>
                        <w:r><w:t>HEADER TOP LINE</w:t></w:r>
                        <w:r><w:drawing><wp:anchor allowOverlap="1" behindDoc="0" distT="0" distB="0" distL="0" distR="0" relativeHeight="0" simplePos="0">
                            <wp:simplePos x="0" y="0"/>
                            <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                            <wp:positionV relativeFrom="paragraph"><wp:posOffset>-124459</wp:posOffset></wp:positionV>
                            <wp:extent cx="1022985" cy="991235"/>
                            <wp:effectExtent l="0" t="0" r="0" b="0"/>
                            {wrap_tag}
                            <wp:docPr id="1" name="Seal"/>
                            <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/2006/picture"/></a:graphic>
                        </wp:anchor></w:drawing></w:r>
                    </w:p>
                    <w:p><w:r><w:t>SECOND HEADER LINE</w:t></w:r></w:p>
                </w:hdr>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                    <w:p><w:r><w:t>Body text</w:t></w:r></w:p>
                    <w:sectPr>
                        <w:headerReference w:type="default" r:id="rIdH1"/>
                        <w:pgSz w:w="11907" w:h="16840"/>
                        <w:pgMar w:top="1418" w:right="1701" w:bottom="1078" w:left="1701" w:header="567" w:footer="709"/>
                    </w:sectPr>
                </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial"/><w:sz w:val="20"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg_extra(
            &doc,
            &styles,
            &settings,
            None,
            None,
            &[ExtraTestPart {
                part_path: "word/header1.xml",
                content_type: CONTENT_TYPE_HEADER,
                rel_id: "rIdH1",
                rel_type: REL_TYPE_HEADER,
                target: "header1.xml",
                xml: &hdr_xml,
            }],
        );
        let measurer = bundled_measurer();
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("hdr wrap")
    };

    let tb_layout = run_case(r#"<wp:wrapTopAndBottom distT="0" distB="0"/>"#);
    let none_layout = run_case(r#"<wp:wrapNone/>"#);

    let tb_page = &tb_layout.pages[0];
    let none_page = &none_layout.pages[0];
    let tb_logo = &tb_page.floating_anchors[0].rect;
    let none_logo = &none_page.floating_anchors[0].rect;
    assert!(
        (tb_logo.y0 - none_logo.y0).abs() < 0.25,
        "wrapTopAndBottom logo must stay anchored at pre-shift y ({} vs {})",
        tb_logo.y0,
        none_logo.y0
    );

    let tb_hdr_p0_y0 = tb_page.headers[0].blocks[0].rect().y0;
    let tb_hdr_p1_y0 = tb_page.headers[0].blocks[1].rect().y0;
    let none_hdr_p0_y0 = none_page.headers[0].blocks[0].rect().y0;
    assert!(
        tb_hdr_p0_y0 >= tb_logo.y1 - 0.5 && tb_hdr_p0_y0 > none_hdr_p0_y0 + 50.0,
        "wrapTopAndBottom must push header p0 ({tb_hdr_p0_y0}) below logo y1 ({}) vs wrapNone ({none_hdr_p0_y0})",
        tb_logo.y1
    );
    assert!(
        tb_hdr_p1_y0 > tb_hdr_p0_y0 + 5.0,
        "subsequent header p1 ({tb_hdr_p1_y0}) must shift cleanly below p0 ({tb_hdr_p0_y0})"
    );
    let tb_body_y0 = tb_page.columns[0].blocks[0].rect().y0;
    let none_body_y0 = none_page.columns[0].blocks[0].rect().y0;
    assert!(
        tb_body_y0 > none_body_y0 + 40.0 && tb_body_y0 >= tb_page.headers[0].rect.y1 - 0.5,
        "body top ({tb_body_y0}) must expand below shifted header ({}) vs wrapNone ({none_body_y0})",
        tb_page.headers[0].rect.y1
    );
}

#[test]
fn footer_floating_wps_textbox_lays_out_text_and_dynamic_fields() {
    let ftr_xml = format!(
        r#"<w:ftr xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}">
                <w:p>
                    <w:r>
                        <w:drawing>
                            <wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="1" behindDoc="0" locked="0" layoutInCell="0" allowOverlap="1">
                                <wp:simplePos x="0" y="0"/>
                                <wp:positionH relativeFrom="page"><wp:posOffset>0</wp:posOffset></wp:positionH>
                                <wp:positionV relativeFrom="page"><wp:posOffset>9601200</wp:posOffset></wp:positionV>
                                <wp:extent cx="7560310" cy="266700"/>
                                <wp:wrapNone/>
                                <wp:docPr id="1" name="ClassificationBanner"/>
                                <a:graphic>
                                    <a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                        <wps:wsp>
                                            <wps:cNvSpPr txBox="1"/>
                                            <wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="7560310" cy="266700"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                            <wps:txbx>
                                                <w:txbxContent>
                                                    <w:p>
                                                        <w:r><w:t xml:space="preserve">Classification: Restricted - p</w:t></w:r>
                                                        <w:fldSimple w:instr=" PAGE "><w:r><w:t>0</w:t></w:r></w:fldSimple>
                                                    </w:p>
                                                </w:txbxContent>
                                            </wps:txbx>
                                            <wps:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/>
                                        </wps:wsp>
                                    </a:graphicData>
                                </a:graphic>
                            </wp:anchor>
                        </w:drawing>
                    </w:r>
                </w:p>
            </w:ftr>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
                <w:body>
                    <w:p><w:r><w:t>Page one body</w:t></w:r></w:p>
                    <w:sectPr>
                        <w:footerReference w:type="default" r:id="rIdF1"/>
                        <w:pgSz w:w="11906" w:h="16838"/>
                        <w:pgMar w:top="1440" w:right="1134" w:bottom="1440" w:left="1134" w:header="708" w:footer="708"/>
                    </w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="20"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg_extra(
        &doc,
        &styles,
        &settings,
        None,
        None,
        &[ExtraTestPart {
            part_path: "word/footer1.xml",
            content_type: CONTENT_TYPE_FOOTER,
            rel_id: "rIdF1",
            rel_type: REL_TYPE_FOOTER,
            target: "footer1.xml",
            xml: &ftr_xml,
        }],
    );
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert_eq!(layout.pages.len(), 1);
    let page = &layout.pages[0];
    assert_eq!(page.floating_anchors.len(), 1);
    let db = page.floating_anchors[0]
        .drawing
        .as_ref()
        .expect("footer textbox drawing");
    assert_eq!(db.textbox_blocks.len(), 1);
    let BlockBox::Paragraph(tb_para) = &db.textbox_blocks[0] else {
        panic!("expected paragraph block inside footer textbox");
    };
    assert_eq!(tb_para.lines.len(), 1);
    let runs = &tb_para.lines[0].runs;
    assert!(
        runs.iter()
            .any(|r| r.kind == crate::model::PositionedRunKind::Text && !r.glyphs.is_empty()),
        "footer textbox must contain shaped text glyphs"
    );
    let page_field_text = runs
        .iter()
        .find(|r| r.kind == crate::model::PositionedRunKind::FieldResult)
        .and_then(|r| r.extras.as_deref())
        .and_then(|e| e.synthetic_text.as_deref())
        .map(String::as_str);
    assert_eq!(
        page_field_text,
        Some("1"),
        "PAGE field inside footer floating textbox must evaluate to current page number"
    );
}
