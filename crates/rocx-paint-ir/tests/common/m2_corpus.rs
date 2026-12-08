use std::collections::BTreeMap;
use std::io::Cursor;

use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES,
    CONTENT_TYPE_HEADER, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER,
    REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_IMAGE, REL_TYPE_NUMBERING,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, VML_NS, WML_NS,
    write_zip_deterministic,
};

const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const PIC_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
const ASVG_NS: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";
const OMML_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
const WORD_COMPAT_URI: &str = "http://schemas.microsoft.com/office/word";

fn build_corpus_png_bytes() -> Vec<u8> {
    let mut img = image::RgbaImage::new(8, 8);
    for y in 0..8 {
        for x in 0..8 {
            let pixel = match (x < 4, y < 4) {
                (true, true) => [210, 45, 45, 255],
                (false, true) => [35, 145, 75, 255],
                (true, false) => [35, 95, 200, 255],
                (false, false) => [235, 185, 30, 255],
            };
            img.put_pixel(x, y, image::Rgba(pixel));
        }
    }
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode corpus png");
    out
}

fn build_corpus_svg_bytes() -> Vec<u8> {
    br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="60" viewBox="0 0 120 60">
        <g opacity="0.85">
            <rect x="4" y="4" width="112" height="52" rx="6" fill="#E8F1FA" stroke="#1F4E79" stroke-width="2" stroke-dasharray="6 3"/>
            <circle cx="30" cy="30" r="14" fill="#2E75B6"/>
            <path d="M56 40 L76 18 L96 36 L108 22" fill="none" stroke="#C55A11" stroke-width="3"/>
        </g>
    </svg>"##
    .to_vec()
}

fn build_corpus_styles_xml() -> String {
    format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:pPr><w:spacing w:after="40" w:line="240" w:lineRule="auto"/></w:pPr>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:cs="Arial"/><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="Heading1">
                <w:name w:val="heading 1"/>
                <w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="0"/><w:spacing w:before="120" w:after="60"/></w:pPr>
                <w:rPr><w:rFonts w:ascii="Cambria" w:hAnsi="Cambria"/><w:b/><w:sz w:val="30"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="TOC1">
                <w:name w:val="toc 1"/>
                <w:basedOn w:val="Normal"/>
            </w:style>
            <w:style w:type="table" w:styleId="M2Grid">
                <w:name w:val="M2 Grid"/>
                <w:tblPr>
                    <w:tblBorders>
                        <w:top w:val="single" w:sz="4" w:color="000000"/>
                        <w:left w:val="single" w:sz="4" w:color="000000"/>
                        <w:bottom w:val="single" w:sz="4" w:color="000000"/>
                        <w:right w:val="single" w:sz="4" w:color="000000"/>
                        <w:insideH w:val="single" w:sz="4" w:color="000000"/>
                        <w:insideV w:val="single" w:sz="4" w:color="000000"/>
                    </w:tblBorders>
                </w:tblPr>
                <w:tblStylePr w:type="firstRow">
                    <w:tcPr><w:shd w:val="clear" w:fill="1F4E79"/></w:tcPr>
                    <w:rPr><w:b/><w:color w:val="FFFFFF"/></w:rPr>
                </w:tblStylePr>
                <w:tblStylePr w:type="band1Horz">
                    <w:tcPr><w:shd w:val="clear" w:fill="F2F2F2"/></w:tcPr>
                </w:tblStylePr>
            </w:style>
        </w:styles>"#
    )
}

fn build_corpus_numbering_xml() -> String {
    format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
            <w:abstractNum w:abstractNumId="1">
                <w:lvl w:ilvl="0">
                    <w:start w:val="1"/>
                    <w:numFmt w:val="bullet"/>
                    <w:lvlText w:val="&#xF0B7;"/>
                    <w:lvlJc w:val="left"/>
                    <w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr>
                    <w:rPr><w:rFonts w:ascii="Symbol" w:hAnsi="Symbol" w:hint="default"/></w:rPr>
                </w:lvl>
            </w:abstractNum>
            <w:abstractNum w:abstractNumId="2">
                <w:lvl w:ilvl="0">
                    <w:start w:val="1"/>
                    <w:numFmt w:val="bullet"/>
                    <w:lvlText w:val="&#xF0A7;"/>
                    <w:lvlJc w:val="left"/>
                    <w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr>
                    <w:rPr><w:rFonts w:ascii="Wingdings" w:hAnsi="Wingdings" w:hint="default"/></w:rPr>
                </w:lvl>
            </w:abstractNum>
            <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
            <w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num>
        </w:numbering>"#
    )
}

fn build_corpus_notes_xml() -> (String, String) {
    let mut overflow_paras = String::new();
    for idx in 1..=36 {
        let mark = if idx == 1 { "<w:footnoteRef/> " } else { "" };
        overflow_paras.push_str(&format!(
            r#"<w:p><w:r>{mark}<w:t xml:space="preserve">Overflow footnote line {idx} verifying continuationSeparator across page boundary.</w:t></w:r></w:p>"#
        ));
    }
    let footnotes = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t xml:space="preserve"> Brief footnote body.</w:t></w:r></w:p></w:footnote>
            <w:footnote w:id="2">{overflow_paras}</w:footnote>
        </w:footnotes>"#
    );
    let endnotes = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
            <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
            <w:endnote w:id="1"><w:p><w:r><w:endnoteRef/><w:t xml:space="preserve"> Corpus endnote collected at docEnd.</w:t></w:r></w:p></w:endnote>
        </w:endnotes>"#
    );
    (footnotes, endnotes)
}

fn build_corpus_hf_xml() -> [(&'static str, String); 6] {
    let h_first = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t xml:space="preserve">Title Header | </w:t></w:r><w:fldSimple w:instr="STYLEREF Heading1"><w:r><w:t>X</w:t></w:r></w:fldSimple></w:p></w:hdr>"#
    );
    let h_even = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t xml:space="preserve">Even Header | Page </w:t></w:r><w:fldSimple w:instr="PAGE"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:hdr>"#
    );
    let h_default = format!(
        r##"<w:hdr xmlns:w="{WML_NS}" xmlns:v="{VML_NS}">
            <w:p><w:r><w:pict>
                <v:shape id="PowerPlusWaterMarkObject1"
                    style="position:absolute;margin-left:0;margin-top:0;width:440pt;height:110pt;rotation:315;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin"
                    fillcolor="#C0C0C0" stroked="f">
                    <v:fill opacity=".4"/>
                    <v:textpath style="font-family:&quot;Calibri&quot;;font-size:1pt" string="CONFIDENTIAL"/>
                </v:shape>
            </w:pict></w:r><w:r><w:t xml:space="preserve">Odd Header | Page </w:t></w:r><w:fldSimple w:instr="PAGE"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p>
        </w:hdr>"##
    );
    let make_ftr = |label: &str| {
        format!(
            r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t xml:space="preserve">{label} | Page </w:t></w:r><w:fldSimple w:instr="PAGE"><w:r><w:t>0</w:t></w:r></w:fldSimple><w:r><w:t xml:space="preserve"> of </w:t></w:r><w:fldSimple w:instr="NUMPAGES"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:ftr>"#
        )
    };
    [
        ("word/header1.xml", h_first),
        ("word/header2.xml", h_even),
        ("word/header3.xml", h_default),
        ("word/footer1.xml", make_ftr("First Footer")),
        ("word/footer2.xml", make_ftr("Even Footer")),
        ("word/footer3.xml", make_ftr("Odd Footer")),
    ]
}

fn build_corpus_table_xml() -> String {
    let mut rows = String::from(
        r#"<w:tr>
            <w:trPr><w:tblHeader/><w:trHeight w:val="440" w:hRule="exact"/></w:trPr>
            <w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Merged Span Header</w:t></w:r></w:p></w:tc>
            <w:tc><w:p><w:r><w:t>Status</w:t></w:r></w:p></w:tc>
        </w:tr>
        <w:tr>
            <w:trPr><w:trHeight w:val="440" w:hRule="exact"/></w:trPr>
            <w:tc>
                <w:tcPr>
                    <w:vMerge w:val="restart"/>
                    <w:tcBorders>
                        <w:bottom w:val="single" w:sz="24" w:color="FF0000"/>
                        <w:right w:val="double" w:sz="8" w:color="0000FF"/>
                    </w:tcBorders>
                </w:tcPr>
                <w:p><w:r><w:t>VMerge Span</w:t></w:r></w:p>
            </w:tc>
            <w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc>
            <w:tc><w:p><w:r><w:t>C1</w:t></w:r></w:p></w:tc>
        </w:tr>
        <w:tr>
            <w:trPr><w:trHeight w:val="440" w:hRule="exact"/></w:trPr>
            <w:tc><w:tcPr><w:vMerge w:val="continue"/></w:tcPr><w:p/></w:tc>
            <w:tc><w:p><w:r><w:t>B2</w:t></w:r></w:p></w:tc>
            <w:tc><w:p><w:r><w:t>C2</w:t></w:r></w:p></w:tc>
        </w:tr>"#,
    );
    for idx in 1..=22 {
        rows.push_str(&format!(
            r#"<w:tr>
                <w:trPr><w:trHeight w:val="480" w:hRule="exact"/></w:trPr>
                <w:tc><w:p><w:r><w:t>Row {idx}</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>Metric {idx}</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>Pass</w:t></w:r></w:p></w:tc>
            </w:tr>"#
        ));
    }
    format!(
        r#"<w:tbl>
            <w:tblPr>
                <w:tblStyle w:val="M2Grid"/>
                <w:tblLook w:val="04A0" w:firstRow="1" w:noHBand="0" w:noVBand="1"/>
                <w:tblW w:w="9000" w:type="dxa"/>
            </w:tblPr>
            <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
            {rows}
        </w:tbl>"#
    )
}

fn build_corpus_drawings_and_omml() -> String {
    let inline_png = r#"<w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="1" name="PngPic"/>
        <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
            <pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Png"/><pic:cNvPicPr/></pic:nvPicPr>
            <pic:blipFill><a:blip r:embed="rIdPng"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
            <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="457200" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>
        </a:graphicData></a:graphic>
    </wp:inline></w:drawing>"#;

    let inline_svg = r#"<w:drawing><wp:inline><wp:extent cx="1097280" cy="548640"/><wp:docPr id="2" name="SvgPic"/>
        <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
            <pic:pic><pic:nvPicPr><pic:cNvPr id="2" name="Svg"/><pic:cNvPicPr/></pic:nvPicPr>
            <pic:blipFill><a:blip r:embed="rIdPng"><a:extLst><a:ext uri="{96DAC541-7B7A-43D3-8B79-37D633B846F1}"><asvg:svgBlip r:embed="rIdSvg"/></a:ext></a:extLst></a:blip><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
            <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1097280" cy="548640"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>
        </a:graphicData></a:graphic>
    </wp:inline></w:drawing>"#;

    let wrap_tight = r#"<w:drawing><wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="76200">
        <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
        <wp:extent cx="914400" cy="685800"/>
        <wp:wrapTight wrapText="bothSides">
            <wp:wrapPolygon edited="0">
                <wp:start x="10800" y="0"/>
                <wp:lineTo x="21600" y="10800"/>
                <wp:lineTo x="10800" y="21600"/>
                <wp:lineTo x="0" y="10800"/>
                <wp:lineTo x="10800" y="0"/>
            </wp:wrapPolygon>
        </wp:wrapTight>
        <wp:docPr id="3" name="TightAnchor"/>
        <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
            <pic:pic><pic:nvPicPr><pic:cNvPr id="3" name="AnchorPng"/><pic:cNvPicPr/></pic:nvPicPr>
            <pic:blipFill><a:blip r:embed="rIdPng"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
            <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="685800"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>
        </a:graphicData></a:graphic>
    </wp:anchor></w:drawing>"#;

    let quadratic_omml = r#"<m:oMathPara><m:oMathParaPr><m:jc m:val="center"/></m:oMathParaPr><m:oMath>
        <m:r><m:t>x=</m:t></m:r>
        <m:f>
            <m:num>
                <m:r><m:t>-b±</m:t></m:r>
                <m:rad><m:radPr><m:degHide m:val="1"/></m:radPr><m:e>
                    <m:sSup><m:e><m:r><m:t>b</m:t></m:r></m:e><m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSup>
                    <m:r><m:t>-4ac</m:t></m:r>
                </m:e></m:rad>
            </m:num>
            <m:den><m:r><m:t>2a</m:t></m:r></m:den>
        </m:f>
    </m:oMath></m:oMathPara>"#;

    format!(
        r#"<w:p><w:r>{wrap_tight}</w:r><w:r><w:t xml:space="preserve">Anchored wp:wrapTight polygon wraps this body paragraph smoothly alongside the diamond graphic contour and checks teh spelling engine deterministically.</w:t></w:r></w:p>
        <w:p><w:r>{inline_png}</w:r><w:r><w:t xml:space="preserve"> PNG + SVG: </w:t></w:r><w:r>{inline_svg}</w:r></w:p>
        <w:p>{quadratic_omml}</w:p>"#
    )
}

fn build_corpus_document_xml() -> String {
    let font_runs = [
        ("Calibri", "Calibri "),
        ("Cambria", "Cambria "),
        ("Arial", "Arial "),
        ("Times New Roman", "Times "),
        ("Courier New", "Mono "),
        ("Century Gothic", "Gothic "),
        ("Segoe UI", "Segoe "),
    ]
    .iter()
    .map(|(fam, label)| {
        format!(
            r#"<w:r><w:rPr><w:rFonts w:ascii="{fam}" w:hAnsi="{fam}" w:cs="{fam}"/></w:rPr><w:t xml:space="preserve">{label}</w:t></w:r>"#
        )
    })
    .collect::<Vec<_>>()
    .join("");

    let mut page2_filler = String::new();
    for i in 1..=22 {
        page2_filler.push_str(&format!(
            r#"<w:p><w:r><w:t>Page two body filler line {i} positioning footnote overflow.</w:t></w:r></w:p>"#
        ));
    }

    let mut col_paras = String::new();
    for i in 1..=8 {
        col_paras.push_str(&format!(
            r#"<w:p><w:r><w:t>Balanced column item {i} inside continuous section.</w:t></w:r></w:p>"#
        ));
    }

    let sec0_hf_refs = r#"
        <w:headerReference w:type="first" r:id="rIdHFirst"/>
        <w:headerReference w:type="even" r:id="rIdHEven"/>
        <w:headerReference w:type="default" r:id="rIdHDef"/>
        <w:footerReference w:type="first" r:id="rIdFFirst"/>
        <w:footerReference w:type="even" r:id="rIdFEven"/>
        <w:footerReference w:type="default" r:id="rIdFDef"/>
        <w:titlePg/>
    "#;

    let drawings_and_omml = build_corpus_drawings_and_omml();
    let table_xml = build_corpus_table_xml();

    format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}" xmlns:asvg="{ASVG_NS}" xmlns:m="{OMML_NS}">
            <w:body>
                <w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o "1-3" \h \z \u </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:bookmarkStart w:id="1" w:name="sec_intro"/><w:r><w:t>M2 Typography Corpus</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
                <w:p>{font_runs}<w:r><w:rPr><w:rFonts w:ascii="Segoe UI" w:hAnsi="Segoe UI"/><w:i/></w:rPr><w:t xml:space="preserve">ItalicSegoe </w:t></w:r><w:r><w:sym w:font="Symbol" w:char="F061"/></w:r><w:r><w:sym w:font="Wingdings" w:char="F06C"/></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Symbol PUA bullet entry</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>Wingdings PUA bullet entry</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/><w:jc w:val="right"/></w:pPr><w:r><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/></w:rPr><w:t>مرحبا Rust DOCX عالم</w:t></w:r></w:p>
                {drawings_and_omml}
                <w:p><w:r><w:t xml:space="preserve">See landscape on page </w:t></w:r><w:fldSimple w:instr="PAGEREF sec_landscape"><w:r><w:t>0</w:t></w:r></w:fldSimple><w:r><w:t xml:space="preserve"> of </w:t></w:r><w:fldSimple w:instr="NUMPAGES"><w:r><w:t>0</w:t></w:r></w:fldSimple><w:r><w:br w:type="page"/></w:r></w:p>
                {page2_filler}
                <w:p><w:pPr><w:sectPr>{sec0_hf_refs}<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/></w:sectPr></w:pPr><w:r><w:t>Citations</w:t><w:footnoteReference w:id="1"/><w:footnoteReference w:id="2"/><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="nextPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:pPr><w:r><w:t>Two-Column Continuous Band</w:t></w:r></w:p>
                {col_paras}
                <w:p><w:pPr><w:sectPr><w:type w:val="continuous"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/><w:cols w:num="2" w:space="720" w:sep="1"/></w:sectPr></w:pPr><w:r><w:t>Balanced band end.</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="continuous"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:pPr><w:r><w:t>Single-column band after balanced columns.</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:bookmarkStart w:id="2" w:name="sec_landscape"/><w:r><w:t>Landscape Table Section</w:t></w:r><w:bookmarkEnd w:id="2"/></w:p>
                {table_xml}
                <w:sectPr><w:type w:val="nextPage"/><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    )
}

/// Builds the deterministic cross-OS M2 corpus `.docx` package bytes.
pub fn build_m2_corpus_docx_bytes() -> Vec<u8> {
    let settings_xml = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:evenAndOddHeaders/><w:endnotePr><w:pos w:val="docEnd"/></w:endnotePr><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="{WORD_COMPAT_URI}" w:val="15"/></w:compat></w:settings>"#
    );
    let (footnotes_xml, endnotes_xml) = build_corpus_notes_xml();
    let hf_parts = build_corpus_hf_xml();

    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/header2.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/header3.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/><Override PartName="/word/footer2.xml" ContentType="{CONTENT_TYPE_FOOTER}"/><Override PartName="/word/footer3.xml" ContentType="{CONTENT_TYPE_FOOTER}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdNum" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/><Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rIdEn" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/><Relationship Id="rIdHFirst" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdHEven" Type="{REL_TYPE_HEADER}" Target="header2.xml"/><Relationship Id="rIdHDef" Type="{REL_TYPE_HEADER}" Target="header3.xml"/><Relationship Id="rIdFFirst" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/><Relationship Id="rIdFEven" Type="{REL_TYPE_FOOTER}" Target="footer2.xml"/><Relationship Id="rIdFDef" Type="{REL_TYPE_FOOTER}" Target="footer3.xml"/><Relationship Id="rIdPng" Type="{REL_TYPE_IMAGE}" Target="media/raster.png"/><Relationship Id="rIdSvg" Type="{REL_TYPE_IMAGE}" Target="media/vector.svg"/></Relationships>"#
    );

    let mut parts: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    parts.insert("[Content_Types].xml".to_owned(), ct.into_bytes());
    parts.insert("_rels/.rels".to_owned(), root_rels.into_bytes());
    parts.insert(
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
    );
    parts.insert(
        "word/document.xml".to_owned(),
        build_corpus_document_xml().into_bytes(),
    );
    parts.insert(
        "word/styles.xml".to_owned(),
        build_corpus_styles_xml().into_bytes(),
    );
    parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());
    parts.insert(
        "word/numbering.xml".to_owned(),
        build_corpus_numbering_xml().into_bytes(),
    );
    parts.insert("word/footnotes.xml".to_owned(), footnotes_xml.into_bytes());
    parts.insert("word/endnotes.xml".to_owned(), endnotes_xml.into_bytes());
    for (path, xml) in hf_parts {
        parts.insert(path.to_owned(), xml.into_bytes());
    }
    parts.insert("word/media/raster.png".to_owned(), build_corpus_png_bytes());
    parts.insert("word/media/vector.svg".to_owned(), build_corpus_svg_bytes());

    let borrowed: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    write_zip_deterministic(&borrowed).expect("deterministic corpus zip")
}
