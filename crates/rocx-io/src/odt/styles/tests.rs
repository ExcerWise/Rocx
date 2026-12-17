use rocx_contracts::{PartId, ResourceLimits};
use rocx_store::{OoxmlPackage, read_xml_bounded, write_zip_deterministic};

use super::{
    OdtLineSpacing, OdtStrike, OdtStyleCatalog, OdtStyleFamily, OdtStyleScope, OdtTextBg,
    OdtVertAlign, OoxmlNumInstance, sanitize_ooxml_style_id,
};
use crate::IoError;
use crate::limits::MAX_ODT_STYLES;
use crate::odt::package::{
    ODF_FO_NS, ODF_LOEXT_NS, ODF_OFFICE_NS, ODF_STYLE_NS, ODF_SVG_NS, ODF_TEXT_NS,
};

fn wrap_styles_doc(inner: &str) -> Vec<u8> {
    format!(
            r#"<office:document-styles xmlns:office="{ODF_OFFICE_NS}" xmlns:style="{ODF_STYLE_NS}" xmlns:text="{ODF_TEXT_NS}" xmlns:fo="{ODF_FO_NS}" xmlns:svg="{ODF_SVG_NS}" xmlns:loext="{ODF_LOEXT_NS}">{inner}</office:document-styles>"#
        )
        .into_bytes()
}

fn wrap_content_doc(inner: &str) -> Vec<u8> {
    format!(
            r#"<office:document-content xmlns:office="{ODF_OFFICE_NS}" xmlns:style="{ODF_STYLE_NS}" xmlns:text="{ODF_TEXT_NS}" xmlns:fo="{ODF_FO_NS}" xmlns:svg="{ODF_SVG_NS}">{inner}</office:document-content>"#
        )
        .into_bytes()
}

fn sample_catalog_for_resolution() -> OdtStyleCatalog {
    let styles_xml = wrap_styles_doc(
        r##"
            <office:font-face-decls>
                <style:font-face style:name="LibSerif" svg:font-family="'Liberation Serif', serif"/>
            </office:font-face-decls>
            <office:styles>
                <style:default-style style:family="paragraph">
                    <style:text-properties style:font-name="LibSerif" fo:font-size="12pt" fo:language="en" fo:country="US"/>
                </style:default-style>
                <style:style style:name="Standard" style:family="paragraph"/>
                <style:style style:name="Heading_20_1" style:display-name="Heading 1" style:family="paragraph" style:parent-style-name="Standard" style:next-style-name="Text_20_body" style:default-outline-level="1">
                    <style:paragraph-properties fo:margin-top="12pt" fo:margin-bottom="6pt" fo:keep-with-next="always"/>
                    <style:text-properties fo:font-size="150%" fo:font-weight="bold" fo:color="#1f4e79"/>
                </style:style>
                <style:style style:name="Text_20_body" style:family="paragraph" style:parent-style-name="Standard"/>
                <style:style style:name="123_20_Custom!" style:family="paragraph" style:parent-style-name="Standard"/>
                <style:style style:name="Emphasis" style:family="text">
                    <style:text-properties fo:font-style="italic"/>
                </style:style>
            </office:styles>
            <office:automatic-styles>
                <style:style style:name="P1" style:family="paragraph" style:parent-style-name="Standard">
                    <style:paragraph-properties fo:text-align="right"/>
                </style:style>
            </office:automatic-styles>
            "##,
    );
    let content_xml = wrap_content_doc(
        r##"
            <office:automatic-styles>
                <style:style style:name="P1" style:family="paragraph" style:parent-style-name="Heading_20_1">
                    <style:paragraph-properties fo:text-align="center" fo:line-height="150%" fo:margin-left="0.5in" fo:text-indent="-0.25in" fo:border="0.75pt solid #000000" fo:background-color="#f2f2f2"/>
                    <style:text-properties fo:font-size="120%" fo:font-style="italic" style:text-underline-style="solid" style:text-underline-width="bold" style:text-line-through-style="solid" style:text-position="super 58%" fo:background-color="#ffff00" fo:text-transform="uppercase" fo:letter-spacing="1pt" text:display="none"/>
                </style:style>
                <style:style style:name="T1" style:family="text" style:parent-style-name="Emphasis">
                    <style:text-properties fo:font-size="80%" fo:font-variant="small-caps" style:text-line-through-style="solid" style:text-line-through-type="double"/>
                </style:style>
            </office:automatic-styles>
            "##,
    );
    let sr = read_xml_bounded(&styles_xml, &ResourceLimits::DEFAULT).expect("styles");
    let cr = read_xml_bounded(&content_xml, &ResourceLimits::DEFAULT).expect("content");
    OdtStyleCatalog::parse(Some(&sr), &cr).expect("parse styles")
}

#[test]
fn maps_well_known_styles_and_isolates_automatic_scopes() {
    let cat = sample_catalog_for_resolution();
    assert_eq!(
        cat.ooxml_style_id(OdtStyleFamily::Paragraph, "Standard"),
        Some("Normal")
    );
    assert_eq!(
        cat.ooxml_style_id(OdtStyleFamily::Paragraph, "Heading_20_1"),
        Some("Heading1")
    );
    assert_eq!(
        cat.ooxml_style_id(OdtStyleFamily::Paragraph, "Text_20_body"),
        Some("BodyText")
    );
    assert_eq!(
        cat.ooxml_style_id(OdtStyleFamily::Paragraph, "123_20_Custom!"),
        Some("S_123_Custom_")
    );

    let hdr_p1 = cat.resolve_paragraph(OdtStyleScope::MasterHeaderFooter, Some("P1"));
    assert_eq!(hdr_p1.p_style_id.as_deref(), Some("Normal"));
    assert_eq!(hdr_p1.direct_para_props.align, Some("right"));
}

#[test]
fn resolves_percentage_font_sizes_and_flattens_text_and_para_props() {
    let cat = sample_catalog_for_resolution();
    let body_p1 = cat.resolve_paragraph(OdtStyleScope::Content, Some("P1"));
    assert_eq!(body_p1.p_style_id.as_deref(), Some("Heading1"));
    assert_eq!(body_p1.named_outline_lvl, Some(0));
    assert_eq!(body_p1.effective_font_size_hp, 43);
    assert_eq!(body_p1.direct_text_props.font_size_hp, Some(43));
    assert_eq!(body_p1.direct_text_props.italic, Some(true));
    assert_eq!(body_p1.direct_text_props.strike, Some(OdtStrike::Single));
    assert_eq!(
        body_p1.direct_text_props.vert_align,
        Some(OdtVertAlign::Superscript)
    );
    assert_eq!(
        body_p1.direct_text_props.highlight_or_bg,
        Some(OdtTextBg::Highlight("yellow"))
    );
    assert_eq!(body_p1.direct_text_props.all_caps, Some(true));
    assert_eq!(body_p1.direct_text_props.letter_spacing_twips, Some(20));
    assert_eq!(body_p1.direct_text_props.vanish, Some(true));
    assert_eq!(body_p1.direct_para_props.align, Some("center"));
    assert_eq!(
        body_p1.direct_para_props.line_spacing,
        Some(OdtLineSpacing::Auto(360))
    );
    assert_eq!(body_p1.direct_para_props.indent_left_twips, Some(720));
    assert_eq!(body_p1.direct_para_props.first_line_twips, Some(-360));
    assert!(body_p1.direct_para_props.borders.has_visible_border());

    let t1 = cat.resolve_text(
        OdtStyleScope::Content,
        Some("T1"),
        body_p1.effective_font_size_hp,
    );
    assert_eq!(t1.r_style_id.as_deref(), Some("Emphasis"));
    assert_eq!(t1.effective_font_size_hp, 34);
    assert_eq!(t1.direct_text_props.small_caps, Some(true));
    assert_eq!(t1.direct_text_props.strike, Some(OdtStrike::Double));
}

#[test]
fn emitted_styles_xml_validates_in_ooxml_package() {
    let cat = sample_catalog_for_resolution();
    let styles_out = cat.build_styles_xml().expect("build styles.xml");
    assert!(styles_out.contains(r#"styleId="Normal""#));
    assert!(styles_out.contains(r#"styleId="DefaultParagraphFont""#));
    assert!(styles_out.contains(r#"styleId="TableNormal""#));
    assert!(styles_out.contains(r#"styleId="NoList""#));
    assert!(styles_out.contains(r#"styleId="Heading1""#));
    assert!(styles_out.contains(r#"styleId="Heading6""#));
    assert!(styles_out.contains(r#"w:ascii="Liberation Serif""#));
    assert!(styles_out.contains(r#"w:sz w:val="36""#));
    assert!(styles_out.contains(r#"w:next w:val="BodyText""#));

    let bytes = write_zip_deterministic(&[
            (
                "[Content_Types].xml".to_owned(),
                br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/></Types>"#.as_slice(),
            ),
            (
                "_rels/.rels".to_owned(),
                br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.as_slice(),
            ),
            (
                "word/_rels/document.xml.rels".to_owned(),
                br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/></Relationships>"#.as_slice(),
            ),
            (
                "word/document.xml".to_owned(),
                br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Hi</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#.as_slice(),
            ),
            ("word/styles.xml".to_owned(), styles_out.as_bytes()),
            (
                "word/settings.xml".to_owned(),
                br#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:defaultTabStop w:val="720"/></w:settings>"#.as_slice(),
            ),
        ])
        .expect("write zip");
    let (pkg, warnings) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("open");
    assert!(warnings.is_empty());
    assert!(
        pkg.part(&PartId::new("word/styles.xml").expect("part"))
            .is_some()
    );
}

#[test]
fn resolves_table_graphic_notes_and_well_known_style_collisions() {
    let styles_xml = wrap_styles_doc(
        r##"
            <office:styles>
                <style:style style:name="Heading 1" style:family="paragraph"/>
                <style:style style:name="Heading_20_1" style:family="paragraph"/>
                <text:notes-configuration text:note-class="footnote" style:num-format="i" text:start-value="2" text:footnotes-position="page" text:start-numbering-at="page"/>
                <text:notes-configuration text:note-class="endnote" style:num-format="I" text:start-value="1"/>
            </office:styles>
            "##,
    );
    let content_xml = wrap_content_doc(
        r##"
            <office:automatic-styles>
                <style:style style:name="Tbl1" style:family="table">
                    <style:table-properties style:width="6in" fo:background-color="#fafafa"/>
                </style:style>
                <style:style style:name="Col1" style:family="table-column">
                    <style:table-column-properties style:column-width="2in" style:rel-column-width="2*"/>
                </style:style>
                <style:style style:name="Row1" style:family="table-row">
                    <style:table-row-properties style:row-height="0.5in" fo:keep-together="always"/>
                </style:style>
                <style:style style:name="Cell1" style:family="table-cell">
                    <style:table-cell-properties fo:padding="0.1in" fo:border="1pt solid #333333" style:vertical-align="middle" style:writing-mode="tb-rl"/>
                </style:style>
                <style:style style:name="Gr1" style:family="graphic">
                    <style:graphic-properties style:wrap="run-through" style:run-through="background" style:horizontal-pos="center" style:horizontal-rel="page" style:vertical-pos="top" style:vertical-rel="page" fo:clip="rect(10pt, 5pt, 10pt, 5pt)"/>
                </style:style>
            </office:automatic-styles>
            "##,
    );
    let sr = read_xml_bounded(&styles_xml, &ResourceLimits::DEFAULT).expect("styles");
    let cr = read_xml_bounded(&content_xml, &ResourceLimits::DEFAULT).expect("content");
    let cat = OdtStyleCatalog::parse(Some(&sr), &cr).expect("parse");

    let id1 = cat.ooxml_style_id(OdtStyleFamily::Paragraph, "Heading 1");
    let id2 = cat.ooxml_style_id(OdtStyleFamily::Paragraph, "Heading_20_1");
    assert_eq!(id1, Some("Heading1"));
    assert!(id2.is_some() && id2 != id1);

    let tbl = cat.resolve_table(OdtStyleScope::Content, Some("Tbl1"));
    assert_eq!(tbl.width_twips, Some(8_640));
    let col = cat.resolve_table_col(OdtStyleScope::Content, Some("Col1"));
    assert_eq!(col.width_twips, Some(2_880));
    let row = cat.resolve_table_row(OdtStyleScope::Content, Some("Row1"));
    assert_eq!(row.height_twips, Some(720));
    assert!(row.height_is_exact);
    assert_eq!(row.cant_split, Some(true));
    let cell = cat.resolve_table_cell(OdtStyleScope::Content, Some("Cell1"));
    assert_eq!(cell.v_align, Some("center"));
    assert_eq!(cell.text_direction, Some("tbRl"));
    assert!(cell.has_visible_borders_or_shading());
    let gr = cat.resolve_graphic(OdtStyleScope::Content, Some("Gr1"));
    assert!(gr.behind_doc);
    assert_eq!(gr.horiz_pos, Some("center"));
    assert_eq!(gr.horiz_rel, "page");
    assert!(cat.footnote_config().is_some());
    assert!(cat.endnote_config().is_some());
}

#[test]
fn enforces_max_odt_styles_and_guards_inheritance_cycles() {
    let mut many = String::from("<office:styles>");
    for i in 0..=MAX_ODT_STYLES {
        many.push_str(&format!(
            r#"<style:style style:name="S{i}" style:family="paragraph"/>"#
        ));
    }
    many.push_str("</office:styles>");
    let sr = read_xml_bounded(&wrap_styles_doc(&many), &ResourceLimits::DEFAULT).unwrap();
    let cr = read_xml_bounded(&wrap_content_doc(""), &ResourceLimits::DEFAULT).unwrap();
    assert!(matches!(
        OdtStyleCatalog::parse(Some(&sr), &cr),
        Err(IoError::LimitExceeded(_))
    ));

    let cycle_styles = wrap_styles_doc(
        r#"
            <office:styles>
                <style:style style:name="A" style:family="paragraph" style:parent-style-name="B"/>
                <style:style style:name="B" style:family="paragraph" style:parent-style-name="A"/>
            </office:styles>
            "#,
    );
    let csr = read_xml_bounded(&cycle_styles, &ResourceLimits::DEFAULT).unwrap();
    let cat = OdtStyleCatalog::parse(Some(&csr), &cr).expect("cyclic styles must not hang");
    let resolved = cat.resolve_paragraph(OdtStyleScope::Content, Some("A"));
    assert_eq!(resolved.p_style_id.as_deref(), Some("A"));
    let xml = cat.build_styles_xml().expect("styles xml");
    assert!(xml.contains(r#"styleId="A""#));
    assert!(xml.contains(r#"styleId="B""#));
}

#[test]
fn parses_list_styles_page_layouts_master_pages_and_sanitizes_ids() {
    assert_eq!(sanitize_ooxml_style_id("My_20_Style"), "My_Style");
    assert_eq!(sanitize_ooxml_style_id("123"), "S_123");
    assert_eq!(sanitize_ooxml_style_id(""), "Style");

    let styles_xml = wrap_styles_doc(
        r#"
            <office:styles>
                <text:list-style style:name="L1">
                    <text:list-level-style-number text:level="1" style:num-format="I" style:num-prefix="(" style:num-suffix=")" text:start-value="3">
                        <style:list-level-properties text:space-before="0.25in" text:min-label-width="0.25in"/>
                    </text:list-level-style-number>
                    <text:list-level-style-bullet text:level="2" text:bullet-char="▪">
                        <style:list-level-properties style:list-level-position-and-space-mode="label-alignment">
                            <style:list-level-label-alignment text:label-followed-by="space" fo:margin-left="1in" fo:text-indent="-0.25in"/>
                        </style:list-level-properties>
                    </text:list-level-style-bullet>
                </text:list-style>
            </office:styles>
            <office:automatic-styles>
                <style:page-layout style:name="pm1">
                    <style:page-layout-properties fo:page-width="11in" fo:page-height="8.5in" style:print-orientation="landscape" fo:margin="0.75in">
                        <style:columns fo:column-count="2" fo:column-gap="0.5in">
                            <style:column-sep/>
                        </style:columns>
                    </style:page-layout-properties>
                </style:page-layout>
            </office:automatic-styles>
            <office:master-styles>
                <style:master-page style:name="Landscape" style:page-layout-name="pm1">
                    <style:header><text:p>Hdr</text:p></style:header>
                    <loext:header-first><text:p>First</text:p></loext:header-first>
                    <style:header-left><text:p>Even</text:p></style:header-left>
                    <style:footer><text:p>Ftr</text:p></style:footer>
                </style:master-page>
            </office:master-styles>
            "#,
    );
    let sr = read_xml_bounded(&styles_xml, &ResourceLimits::DEFAULT).unwrap();
    let cr = read_xml_bounded(&wrap_content_doc(""), &ResourceLimits::DEFAULT).unwrap();
    let cat = OdtStyleCatalog::parse(Some(&sr), &cr).unwrap();

    let pl = cat.page_layout("pm1").expect("page layout");
    assert!(pl.landscape);
    assert_eq!(pl.width_twips, 15_840);
    assert_eq!(pl.height_twips, 12_240);
    assert_eq!(pl.margin_left_twips, 1080);
    assert_eq!(pl.col_count, 2);
    assert_eq!(pl.col_space_twips, 720);
    assert!(pl.col_sep);

    let mp = cat.master_page("Landscape").expect("master page");
    assert!(mp.header.is_some());
    assert!(mp.header_first.is_some());
    assert!(mp.header_left.is_some());
    assert!(mp.footer.is_some());

    let ls = cat
        .resolve_list_style(OdtStyleScope::Content, "L1")
        .unwrap();
    let num_xml = cat
        .build_numbering_xml(&[OoxmlNumInstance {
            num_id: 3,
            abstract_num_id: ls.abstract_num_id,
            start_overrides: vec![(0, 7)],
        }])
        .unwrap();
    assert!(num_xml.contains(r#"<w:numFmt w:val="upperRoman"/>"#));
    assert!(num_xml.contains(r#"<w:lvlText w:val="(%1)"/>"#));
    assert!(num_xml.contains(r#"<w:suff w:val="space"/>"#));
    assert!(num_xml.contains(r#"<w:startOverride w:val="7"/>"#));
}

#[test]
fn resolves_named_text_props_by_ooxml_id_and_builtin_hyperlink_fallback() {
    let styles_xml = wrap_styles_doc(
        r##"
            <office:styles>
                <style:style style:name="Strong_20_Emphasis" style:family="text">
                    <style:text-properties fo:font-weight="bold"/>
                </style:style>
                <style:style style:name="BaseLink" style:family="text">
                    <style:text-properties fo:color="#123456"/>
                </style:style>
                <style:style style:name="Internet_20_link" style:family="text" style:parent-style-name="BaseLink">
                    <style:text-properties style:text-underline-style="solid" style:text-underline-type="single"/>
                </style:style>
            </office:styles>
            "##,
    );
    let sr = read_xml_bounded(&styles_xml, &ResourceLimits::DEFAULT).expect("styles");
    let cr = read_xml_bounded(&wrap_content_doc(""), &ResourceLimits::DEFAULT).expect("content");
    let cat = OdtStyleCatalog::parse(Some(&sr), &cr).expect("parse");

    let strong = cat.resolve_named_text_props(OdtStyleScope::Content, "Strong_Emphasis", 24);
    assert_eq!(strong.bold, Some(true));

    let custom_link = cat.resolve_named_text_props(OdtStyleScope::Content, "Hyperlink", 24);
    assert_eq!(custom_link.color.as_deref(), Some("123456"));
    assert_eq!(
        custom_link.underline.as_ref().map(|u| u.spec.style),
        Some("solid")
    );

    let fallback_cat = OdtStyleCatalog::parse(None, &cr).expect("empty catalog");
    let builtin_link =
        fallback_cat.resolve_named_text_props(OdtStyleScope::Content, "Hyperlink", 24);
    assert_eq!(builtin_link.color.as_deref(), Some("0563C1"));
    assert_eq!(
        builtin_link.underline.as_ref().map(|u| u.spec.style),
        Some("solid")
    );
}

#[test]
fn resolves_drop_cap_word_ladder_no_limit_and_positive_hyphenate_inheritance() {
    use super::{OdtBorders, write_pg_borders_xml};

    let styles_xml = wrap_styles_doc(
        r#"
            <office:styles>
                <style:default-style style:family="paragraph">
                    <style:paragraph-properties fo:hyphenation-ladder-count="no-limit"/>
                    <style:text-properties fo:hyphenate="false" fo:hyphenation-remain-char-count="4" fo:hyphenation-push-char-count="4"/>
                </style:default-style>
                <style:style style:name="Standard" style:family="paragraph"/>
                <style:style style:name="NoHyphen" style:family="paragraph" style:parent-style-name="Standard">
                    <style:text-properties fo:hyphenate="false"/>
                </style:style>
                <style:style style:name="HyphenOn" style:family="paragraph" style:parent-style-name="NoHyphen">
                    <style:text-properties fo:hyphenate="true"/>
                </style:style>
                <text:linenumbering-configuration text:number-lines="false"/>
            </office:styles>
            "#,
    );
    let sr = read_xml_bounded(&styles_xml, &ResourceLimits::DEFAULT).expect("styles");
    let cr = read_xml_bounded(&wrap_content_doc(""), &ResourceLimits::DEFAULT).expect("content");
    let cat = OdtStyleCatalog::parse(Some(&sr), &cr).expect("parse");

    assert!(cat.line_numbering().is_none());
    let hs = cat.hyphenation_settings();
    assert!(!hs.auto_hyphenation);
    assert_eq!(hs.consecutive_hyphen_limit, 0);
    assert_eq!(hs.min_leading_chars, 4);
    assert_eq!(hs.min_trailing_chars, 4);
    assert_eq!(hs.min_word_length, 8);

    let named_xml = cat.build_styles_xml().expect("styles xml");
    assert!(named_xml.contains("<w:suppressAutoHyphens/>"));
    assert!(named_xml.contains(r#"<w:suppressAutoHyphens w:val="0"/>"#));

    let mut empty_pg_borders = String::new();
    write_pg_borders_xml(&mut empty_pg_borders, &OdtBorders::default()).expect("empty borders");
    assert!(empty_pg_borders.is_empty());
}

#[test]
fn office_document_single_xml_root_word_normal_ids_and_cell_text_direction() {
    let single_doc = format!(
            r#"<office:document xmlns:office="{ODF_OFFICE_NS}" xmlns:style="{ODF_STYLE_NS}" xmlns:text="{ODF_TEXT_NS}" xmlns:fo="{ODF_FO_NS}" xmlns:loext="{ODF_LOEXT_NS}">
                <office:styles>
                    <style:style style:name="Normal" style:family="paragraph"/>
                    <style:style style:name="DefaultParagraphFont" style:family="text"/>
                    <style:style style:name="BlockText" style:family="paragraph"/>
                </office:styles>
                <office:automatic-styles>
                    <style:page-layout style:name="Mpm1"/>
                    <style:style style:name="CellTbRl" style:family="table-cell">
                        <style:table-cell-properties style:writing-mode="tb-rl"/>
                    </style:style>
                    <style:style style:name="CellBtLr" style:family="table-cell">
                        <style:table-cell-properties loext:writing-mode="bt-lr"/>
                    </style:style>
                </office:automatic-styles>
                <office:master-styles>
                    <style:master-page style:name="Standard" style:page-layout-name="Mpm1"/>
                </office:master-styles>
                <office:body><office:text><text:p text:style-name="Normal">Hi</text:p></office:text></office:body>
            </office:document>"#
        )
        .into_bytes();
    let cr = read_xml_bounded(&single_doc, &ResourceLimits::DEFAULT).expect("single xml");
    let cat = OdtStyleCatalog::parse(None, &cr).expect("parse office:document");
    assert!(cat.master_page("Standard").is_some());
    assert_eq!(
        cat.resolve_paragraph(OdtStyleScope::Content, Some("Normal"))
            .p_style_id
            .as_deref(),
        Some("Normal")
    );
    assert_eq!(
        cat.resolve_text(OdtStyleScope::Content, Some("DefaultParagraphFont"), 24)
            .r_style_id
            .as_deref(),
        Some("DefaultParagraphFont")
    );
    assert_eq!(
        cat.resolve_table_cell(OdtStyleScope::Content, Some("CellTbRl"))
            .text_direction,
        Some("tbRl")
    );
    assert_eq!(
        cat.resolve_table_cell(OdtStyleScope::Content, Some("CellBtLr"))
            .text_direction,
        Some("btLr")
    );
    let styles_xml = cat.build_styles_xml().expect("build styles");
    assert!(styles_xml.contains(r#"w:styleId="Normal""#));
    assert!(styles_xml.contains(r#"w:styleId="DefaultParagraphFont""#));
}

#[test]
fn default_paragraph_without_spacing_does_not_inject_word_spacing() {
    let styles_doc = br#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document-styles
                xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
                xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
                xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0">
                <office:styles>
                    <style:default-style style:family="paragraph">
                        <style:paragraph-properties style:line-break="strict"/>
                    </style:default-style>
                </office:styles>
            </office:document-styles>"#;
    let sr = read_xml_bounded(styles_doc, &ResourceLimits::DEFAULT).expect("styles xml");
    let empty_content = br#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document-content
                xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0">
                <office:body><office:text/></office:body>
            </office:document-content>"#;
    let cr = read_xml_bounded(empty_content, &ResourceLimits::DEFAULT).expect("content xml");
    let cat = OdtStyleCatalog::parse(Some(&sr), &cr).expect("parse styles");
    let styles_xml = cat.build_styles_xml().expect("build styles");
    assert!(
        styles_xml.contains("<w:pPrDefault><w:pPr/></w:pPrDefault>"),
        "unexpected synthetic docDefaults spacing: {styles_xml}"
    );
}
