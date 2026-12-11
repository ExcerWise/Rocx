//! Task 2 TDD integration tests for `rocx-layout`:
//! DrawingML `<c:chart>` resolution & lowering into `DrawingBox::diagram_shapes`
//! covering chartSpace/plotArea `spPr` borders & dashes, title, legend, axes, gridlines,
//! and bar, line, area, pie, and scatter chart series.

#![forbid(unsafe_code)]

use std::sync::Arc;

use rocx_contracts::{ResourceLimits, ShapeStrokeDash};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{
    BlockBox, DiagramShapeBox, InlineSpacerKind, LayoutOptions, PageLayout, layout_document_full,
};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const C_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const CHART_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart";
const CHART_CT: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";

fn build_chart_pkg(chart_xml: Option<&str>, rel_id: &str) -> OoxmlPackage {
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
</w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:c="{C_NS}">
  <w:body>
    <w:p>
      <w:r>
        <w:drawing>
          <wp:inline>
            <wp:extent cx="4572000" cy="3048000"/>
            <wp:docPr id="1" name="Chart 1"/>
            <a:graphic>
              <a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart">
                <c:chart r:id="{rel_id}"/>
              </a:graphicData>
            </a:graphic>
          </wp:inline>
        </w:drawing>
      </w:r>
    </w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#
    );

    let extra_ct = if chart_xml.is_some() {
        format!(r#"<Override PartName="/word/charts/chart1.xml" ContentType="{CHART_CT}"/>"#)
    } else {
        String::new()
    };
    let extra_rel = if chart_xml.is_some() {
        format!(r#"<Relationship Id="rIdChart" Type="{CHART_REL}" Target="charts/chart1.xml"/>"#)
    } else {
        String::new()
    };
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="{OPC_CONTENT_TYPES_NS}">
  <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
  <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
  <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
  {extra_ct}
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
  <Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
  <Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
  {extra_rel}
</Relationships>"#
    );
    let mut entries: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), ct.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        ("word/_rels/document.xml.rels".to_owned(), doc_rels.into_bytes()),
        ("word/document.xml".to_owned(), doc_xml.into_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.into_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.into_bytes()),
    ];
    if let Some(xml) = chart_xml {
        entries.push(("word/charts/chart1.xml".to_owned(), xml.as_bytes().to_vec()));
    }
    let refs: Vec<(String, &[u8])> = entries.iter().map(|(k, v)| (k.clone(), v.as_slice())).collect();
    let bytes = write_zip_deterministic(&refs).expect("zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open")
        .0
}

fn first_drawing_shapes(chart_xml: Option<&str>, rel_id: &str) -> Vec<DiagramShapeBox> {
    let pkg = build_chart_pkg(chart_xml, rel_id);
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(fonts);
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let page: &PageLayout = &layout.pages[0];
    let BlockBox::Paragraph(p) = &page.columns[0].blocks[0] else {
        panic!("expected paragraph");
    };
    p.lines[0]
        .spacers
        .iter()
        .find_map(|sp| match &sp.kind {
            InlineSpacerKind::InlineDrawing(Some(db)) => Some(db.diagram_shapes.to_vec()),
            _ => None,
        })
        .expect("inline drawing box")
}

#[test]
fn chart_renders_chart_space_plot_area_dashes_title_legend_axes_and_bars() {
    let chart_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<c:chartSpace xmlns:c="{C_NS}" xmlns:a="{A_NS}">
  <c:chart>
    <c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Quarterly Revenue</a:t></a:r></a:p></c:rich></c:tx></c:title>
    <c:plotArea>
      <c:barChart>
        <c:barDir val="col"/>
        <c:grouping val="clustered"/>
        <c:ser>
          <c:idx val="0"/><c:order val="0"/>
          <c:tx><c:strRef><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>Q1</c:v></c:pt></c:strCache></c:strRef></c:tx>
          <c:spPr><a:solidFill><a:srgbClr val="4472C4"/></a:solidFill><a:ln w="38100"><a:solidFill><a:srgbClr val="1F4E79"/></a:solidFill><a:prstDash val="sysDot"/></a:ln></c:spPr>
          <c:cat><c:strRef><c:strCache><c:ptCount val="3"/><c:pt idx="0"><c:v>Alpha</c:v></c:pt><c:pt idx="1"><c:v>Beta</c:v></c:pt><c:pt idx="2"><c:v>Gamma</c:v></c:pt></c:strCache></c:strRef></c:cat>
          <c:val><c:numRef><c:numCache><c:ptCount val="3"/><c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>25</c:v></c:pt><c:pt idx="2"><c:v>18</c:v></c:pt></c:numCache></c:numRef></c:val>
        </c:ser>
        <c:ser>
          <c:idx val="1"/><c:order val="1"/>
          <c:tx><c:strRef><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>Q2</c:v></c:pt></c:strCache></c:strRef></c:tx>
          <c:spPr><a:solidFill><a:srgbClr val="ED7D31"/></a:solidFill></c:spPr>
          <c:cat><c:strRef><c:strCache><c:ptCount val="3"/><c:pt idx="0"><c:v>Alpha</c:v></c:pt><c:pt idx="1"><c:v>Beta</c:v></c:pt><c:pt idx="2"><c:v>Gamma</c:v></c:pt></c:strCache></c:strRef></c:cat>
          <c:val><c:numRef><c:numCache><c:ptCount val="3"/><c:pt idx="0"><c:v>14</c:v></c:pt><c:pt idx="1"><c:v>20</c:v></c:pt><c:pt idx="2"><c:v>30</c:v></c:pt></c:numCache></c:numRef></c:val>
        </c:ser>
      </c:barChart>
      <c:catAx><c:axId val="1"/><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx>
      <c:valAx><c:axId val="2"/><c:delete val="0"/><c:axPos val="l"/><c:majorGridlines/><c:crossAx val="1"/></c:valAx>
      <c:spPr><a:noFill/><a:ln w="19050"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill><a:prstDash val="lgDashDot"/></a:ln></c:spPr>
    </c:plotArea>
    <c:legend><c:legendPos val="b"/></c:legend>
  </c:chart>
  <c:spPr><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill><a:ln w="38100"><a:solidFill><a:srgbClr val="0070C0"/></a:solidFill><a:prstDash val="sysDash"/></a:ln></c:spPr>
</c:chartSpace>"#
    );
    let shapes = first_drawing_shapes(Some(&chart_xml), "rIdChart");
    assert!(shapes.len() >= 10, "expected full bar chart shapes, got {}", shapes.len());

    // Chart area dashed border (sysDash -> Dash) and plot area border (lgDashDot -> DashDot)
    assert!(
        shapes.iter().any(|s| s.stroke_width_pt >= 2.5 && s.stroke_dash == ShapeStrokeDash::Dash),
        "chartSpace spPr border with sysDash must map to ShapeStrokeDash::Dash"
    );
    assert!(
        shapes.iter().any(|s| s.stroke_width_pt >= 1.2 && s.stroke_dash == ShapeStrokeDash::DashDot),
        "plotArea spPr border with lgDashDot must map to ShapeStrokeDash::DashDot"
    );
    // Series 0 bars with sysDot border & Series 1 bars
    let s0_bars = shapes
        .iter()
        .filter(|s| s.stroke_dash == ShapeStrokeDash::Dot && s.fill_color.is_some())
        .count();
    assert_eq!(s0_bars, 3, "expected 3 series-0 dotted-border bars, got {s0_bars}");

    let total_runs: usize = shapes.iter().map(|s| s.runs.len()).sum();
    assert!(total_runs >= 4, "expected title, axis ticks, and legend text runs, got {total_runs}");
}

#[test]
fn chart_renders_line_area_pie_and_scatter_charts() {
    let variants = [
        r#"<c:lineChart><c:ser><c:idx val="0"/><c:spPr><a:ln w="25400"><a:solidFill><a:srgbClr val="00B050"/></a:solidFill></a:ln></c:spPr>
               <c:cat><c:strLit><c:pt idx="0"><c:v>A</c:v></c:pt><c:pt idx="1"><c:v>B</c:v></c:pt><c:pt idx="2"><c:v>C</c:v></c:pt></c:strLit></c:cat>
               <c:val><c:numLit><c:pt idx="0"><c:v>5</c:v></c:pt><c:pt idx="1"><c:v>15</c:v></c:pt><c:pt idx="2"><c:v>10</c:v></c:pt></c:numLit></c:val></c:ser></c:lineChart>"#.to_string(),
        r#"<c:areaChart><c:ser><c:idx val="0"/><c:spPr><a:solidFill><a:srgbClr val="5B9BD5"/></a:solidFill></c:spPr>
               <c:cat><c:strLit><c:pt idx="0"><c:v>A</c:v></c:pt><c:pt idx="1"><c:v>B</c:v></c:pt><c:pt idx="2"><c:v>C</c:v></c:pt></c:strLit></c:cat>
               <c:val><c:numLit><c:pt idx="0"><c:v>4</c:v></c:pt><c:pt idx="1"><c:v>9</c:v></c:pt><c:pt idx="2"><c:v>7</c:v></c:pt></c:numLit></c:val></c:ser></c:areaChart>"#.to_string(),
        r#"<c:pieChart><c:ser><c:idx val="0"/>
               <c:cat><c:strLit><c:pt idx="0"><c:v>X</c:v></c:pt><c:pt idx="1"><c:v>Y</c:v></c:pt></c:strLit></c:cat>
               <c:val><c:numLit><c:pt idx="0"><c:v>30</c:v></c:pt><c:pt idx="1"><c:v>70</c:v></c:pt></c:numLit></c:val></c:ser></c:pieChart>"#.to_string(),
        r#"<c:scatterChart><c:ser><c:idx val="0"/>
               <c:xVal><c:numLit><c:pt idx="0"><c:v>1</c:v></c:pt><c:pt idx="1"><c:v>3</c:v></c:pt></c:numLit></c:xVal>
               <c:yVal><c:numLit><c:pt idx="0"><c:v>2</c:v></c:pt><c:pt idx="1"><c:v>8</c:v></c:pt></c:numLit></c:yVal></c:ser></c:scatterChart>"#.to_string(),
    ];
    for body in variants {
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<c:chartSpace xmlns:c="{C_NS}" xmlns:a="{A_NS}"><c:chart><c:plotArea>{body}</c:plotArea></c:chart></c:chartSpace>"#
        );
        let shapes = first_drawing_shapes(Some(&xml), "rIdChart");
        assert!(
            shapes.iter().any(|s| s.vector_path.is_some()),
            "chart variant must emit vector paths: {body}"
        );
    }
}

#[test]
fn missing_or_malformed_chart_degrades_gracefully() {
    let shapes_missing = first_drawing_shapes(None, "rIdMissing");
    assert!(shapes_missing.is_empty());

    let shapes_bad_xml = first_drawing_shapes(Some("<not-a-chart/>"), "rIdChart");
    assert!(shapes_bad_xml.is_empty());
}
