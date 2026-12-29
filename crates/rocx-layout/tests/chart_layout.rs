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
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.into_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.into_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.into_bytes()),
    ];
    if let Some(xml) = chart_xml {
        entries.push(("word/charts/chart1.xml".to_owned(), xml.as_bytes().to_vec()));
    }
    let refs: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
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
    assert!(
        shapes.len() >= 10,
        "expected full bar chart shapes, got {}",
        shapes.len()
    );

    // Chart area dashed border (sysDash -> Dash) and plot area border (lgDashDot -> DashDot)
    assert!(
        shapes
            .iter()
            .any(|s| s.stroke_width_pt >= 2.5 && s.stroke_dash == ShapeStrokeDash::Dash),
        "chartSpace spPr border with sysDash must map to ShapeStrokeDash::Dash"
    );
    assert!(
        shapes
            .iter()
            .any(|s| s.stroke_width_pt >= 1.2 && s.stroke_dash == ShapeStrokeDash::DashDot),
        "plotArea spPr border with lgDashDot must map to ShapeStrokeDash::DashDot"
    );
    // Series 0 bars with sysDot border & Series 1 bars
    let s0_bars = shapes
        .iter()
        .filter(|s| s.stroke_dash == ShapeStrokeDash::Dot && s.fill_color.is_some())
        .count();
    assert_eq!(
        s0_bars, 3,
        "expected 3 series-0 dotted-border bars, got {s0_bars}"
    );

    let total_runs: usize = shapes.iter().map(|s| s.runs.len()).sum();
    assert!(
        total_runs >= 4,
        "expected title, axis ticks, and legend text runs, got {total_runs}"
    );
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

mod extended_charts {
    use std::sync::Arc;

    use kurbo::PathEl;
    use rocx_contracts::{ResourceLimits, ShapeStrokeDash};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer, VerticalRunOrientation};
    use rocx_layout::{
        BlockBox, DiagramShapeBox, InlineSpacerKind, LayoutOptions, PageLayout, RgbColor,
        layout_document_full,
    };
    use rocx_store::{
        C16R2_NS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
        CONTENT_TYPE_STYLES, CX_NS, CX1_NS, MC_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
        REL_TYPE_CHART, REL_TYPE_CHART_EX, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use super::{A_NS, C_NS, R_NS, WP_NS, build_chart_pkg, first_drawing_shapes};

    fn shape_text(s: &DiagramShapeBox) -> String {
        let mut combined = String::new();
        for r in &s.runs {
            if let Some(t) = r.synthetic_text() {
                combined.push_str(t);
            }
        }
        combined
    }

    fn collect_texts(shapes: &[DiagramShapeBox]) -> Vec<String> {
        shapes
            .iter()
            .map(shape_text)
            .filter(|t| !t.is_empty())
            .collect()
    }

    fn count_subpaths(path: &kurbo::BezPath) -> usize {
        path.elements()
            .iter()
            .filter(|e| matches!(e, PathEl::MoveTo(_)))
            .count()
    }

    fn signed_polygon_area_of_first_subpath(path: &kurbo::BezPath) -> f64 {
        let mut pts = Vec::new();
        for el in path.elements() {
            match el {
                PathEl::MoveTo(p) => {
                    if !pts.is_empty() {
                        break;
                    }
                    pts.push(*p);
                }
                PathEl::LineTo(p) => pts.push(*p),
                PathEl::CurveTo(_, _, p) => pts.push(*p),
                PathEl::QuadTo(_, p) => pts.push(*p),
                PathEl::ClosePath => break,
            }
        }
        if pts.len() < 3 {
            return 0.0;
        }
        let mut sum = 0.0;
        for i in 0..pts.len() {
            let a = pts[i];
            let b = pts[(i + 1) % pts.len()];
            sum += a.x * b.y - b.x * a.y;
        }
        sum * 0.5
    }

    fn build_custom_drawing_pkg(
        graphic_inner_xml: &str,
        chart_part_path: &str,
        rel_type: &str,
        rel_target: &str,
        rel_id: &str,
        chart_xml: &str,
    ) -> OoxmlPackage {
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
</w:styles>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:c="{C_NS}" xmlns:mc="{MC_NS}" xmlns:cx="{CX_NS}" xmlns:cx1="{CX1_NS}" xmlns:c16r2="{C16R2_NS}">
  <w:body>
    <w:p>
      <w:r>
        <w:drawing>
          <wp:inline>
            <wp:extent cx="4572000" cy="3048000"/>
            <wp:docPr id="1" name="ChartEx 1"/>
            <a:graphic>
              {graphic_inner_xml}
            </a:graphic>
          </wp:inline>
        </w:drawing>
      </w:r>
    </w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#
        );
        let ct_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="{OPC_CONTENT_TYPES_NS}">
  <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
  <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
  <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
  <Override PartName="{chart_part_path}" ContentType="application/vnd.ms-office.chartex+xml"/>
</Types>"#
        );
        let root_rels_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>
</Relationships>"#
        );
        let doc_rels_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
  <Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
  <Relationship Id="{rel_id}" Type="{rel_type}" Target="{rel_target}"/>
</Relationships>"#
        );
        let zip_part = chart_part_path.trim_start_matches('/').to_owned();
        let entries: Vec<(String, Vec<u8>)> = vec![
            ("[Content_Types].xml".to_owned(), ct_xml.into_bytes()),
            ("_rels/.rels".to_owned(), root_rels_xml.into_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels_xml.into_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.into_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.into_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.into_bytes()),
            (zip_part, chart_xml.as_bytes().to_vec()),
        ];
        let refs: Vec<(String, &[u8])> = entries
            .iter()
            .map(|(k, v)| (k.clone(), v.as_slice()))
            .collect();
        let bytes = write_zip_deterministic(&refs).expect("zip");
        let _ = (C16R2_NS, REL_TYPE_CHART);
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open")
            .0
    }

    fn extract_shapes(pkg: &OoxmlPackage) -> Vec<DiagramShapeBox> {
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(fonts);
        let layout =
            layout_document_full(pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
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
            .unwrap_or_default()
    }

    #[test]
    fn combo_multi_plot_matches_primary_and_secondary_axes() {
        let xml = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}" xmlns:a="{A_NS}">
  <c:chart>
    <c:title><c:tx><c:rich><a:p><a:r><a:t>Combo Sales &amp; Margin</a:t></a:r></a:p></c:rich></c:tx></c:title>
    <c:plotArea>
      <c:barChart>
        <c:barDir val="col"/><c:grouping val="clustered"/>
        <c:ser><c:idx val="0"/><c:order val="0"/>
          <c:tx><c:v>Units</c:v></c:tx>
          <c:cat><c:strLit><c:ptCount val="3"/>
            <c:pt idx="0"><c:v>Q1</c:v></c:pt><c:pt idx="1"><c:v>Q2</c:v></c:pt><c:pt idx="2"><c:v>Q3</c:v></c:pt>
          </c:strLit></c:cat>
          <c:val><c:numLit><c:ptCount val="3"/>
            <c:pt idx="0"><c:v>100</c:v></c:pt><c:pt idx="1"><c:v>160</c:v></c:pt><c:pt idx="2"><c:v>140</c:v></c:pt>
          </c:numLit></c:val>
        </c:ser>
        <c:axId val="10"/><c:axId val="20"/>
      </c:barChart>
      <c:lineChart>
        <c:ser><c:idx val="1"/><c:order val="1"/>
          <c:tx><c:v>Margin %</c:v></c:tx>
          <c:cat><c:strLit><c:ptCount val="3"/>
            <c:pt idx="0"><c:v>Q1</c:v></c:pt><c:pt idx="1"><c:v>Q2</c:v></c:pt><c:pt idx="2"><c:v>Q3</c:v></c:pt>
          </c:strLit></c:cat>
          <c:val><c:numLit><c:ptCount val="3"/>
            <c:pt idx="0"><c:v>18</c:v></c:pt><c:pt idx="1"><c:v>25</c:v></c:pt><c:pt idx="2"><c:v>22</c:v></c:pt>
          </c:numLit></c:val>
        </c:ser>
        <c:axId val="10"/><c:axId val="30"/>
      </c:lineChart>
      <c:catAx><c:axId val="10"/><c:scaling/><c:axPos val="b"/>
        <c:title><c:tx><c:rich><a:p><a:r><a:t>Quarter</a:t></a:r></a:p></c:rich></c:tx></c:title>
      </c:catAx>
      <c:valAx><c:axId val="20"/><c:scaling/><c:axPos val="l"/><c:majorGridlines/><c:minorGridlines/>
        <c:title><c:tx><c:rich><a:p><a:r><a:t>Volume</a:t></a:r></a:p></c:rich></c:tx></c:title>
      </c:valAx>
      <c:valAx><c:axId val="30"/><c:scaling><c:min val="0"/><c:max val="30"/></c:scaling><c:axPos val="r"/>
        <c:title><c:tx><c:rich><a:p><a:r><a:t>Rate</a:t></a:r></a:p></c:rich></c:tx></c:title>
      </c:valAx>
    </c:plotArea>
    <c:legend><c:legendPos val="b"/></c:legend>
  </c:chart>
</c:chartSpace>"#
        );
        let shapes = first_drawing_shapes(Some(&xml), "rIdChart");
        let texts = collect_texts(&shapes);
        assert!(texts.iter().any(|t| t == "Combo Sales & Margin"));
        assert!(texts.iter().any(|t| t == "Units"));
        assert!(texts.iter().any(|t| t == "Margin %"));
        assert!(texts.iter().any(|t| t == "Quarter"));
        assert!(texts.iter().any(|t| t == "Volume"));
        assert!(texts.iter().any(|t| t == "Rate"));
        // Primary volume title on left, secondary rate title on right.
        let vol_x = shapes
            .iter()
            .find(|s| shape_text(s) == "Volume")
            .unwrap()
            .rect
            .x0;
        let rate_x = shapes
            .iter()
            .find(|s| shape_text(s) == "Rate")
            .unwrap()
            .rect
            .x0;
        assert!(
            rate_x > vol_x + 150.0,
            "secondary title x={rate_x} must be right of primary x={vol_x}"
        );
        // Filled bars + polyline path.
        assert!(
            shapes
                .iter()
                .filter(|s| s.fill_color.is_some() && s.vector_path.is_none())
                .count()
                >= 4
        );
        assert!(
            shapes
                .iter()
                .any(|s| s.vector_path.is_some() && s.stroke_color.is_some())
        );
    }

    #[test]
    fn radar_standard_marker_and_filled_variants_render() {
        for (style, expect_fill, expect_markers) in [
            ("standard", false, false),
            ("marker", false, true),
            ("filled", true, false),
        ] {
            let xml = format!(
                r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart><c:plotArea>
    <c:radarChart>
      <c:radarStyle val="{style}"/>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:cat><c:strLit><c:ptCount val="5"/>
          <c:pt idx="0"><c:v>Speed</c:v></c:pt><c:pt idx="1"><c:v>Power</c:v></c:pt>
          <c:pt idx="2"><c:v>Range</c:v></c:pt><c:pt idx="3"><c:v>Weight</c:v></c:pt>
          <c:pt idx="4"><c:v>Cost</c:v></c:pt>
        </c:strLit></c:cat>
        <c:val><c:numLit><c:ptCount val="5"/>
          <c:pt idx="0"><c:v>80</c:v></c:pt><c:pt idx="1"><c:v>65</c:v></c:pt>
          <c:pt idx="2"><c:v>90</c:v></c:pt><c:pt idx="3"><c:v>50</c:v></c:pt>
          <c:pt idx="4"><c:v>70</c:v></c:pt>
        </c:numLit></c:val>
      </c:ser>
      <c:axId val="1"/><c:axId val="2"/>
    </c:radarChart>
    <c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/></c:catAx>
    <c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="l"/></c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
            );
            let shapes = first_drawing_shapes(Some(&xml), "rIdChart");
            let texts = collect_texts(&shapes);
            assert!(
                texts.iter().any(|t| t == "Speed"),
                "missing radar vertex label"
            );
            assert!(texts.iter().any(|t| t == "Cost"));
            let has_closed_filled_poly = shapes.iter().any(|s| {
                s.fill_color.is_some()
                    && s.vector_path.as_ref().is_some_and(|p| {
                        p.elements().iter().any(|e| matches!(e, PathEl::ClosePath))
                    })
            });
            assert_eq!(has_closed_filled_poly, expect_fill, "style={style}");
            let marker_count = shapes
                .iter()
                .filter(|s| {
                    s.fill_color.is_some()
                        && s.vector_path.is_some()
                        && s.rect.width() <= 12.0
                        && s.rect.height() <= 12.0
                })
                .count();
            if expect_markers {
                assert!(
                    marker_count >= 5,
                    "expected vertex markers for marker radar"
                );
            }
        }
    }

    #[test]
    fn surface_and_surface3d_wireframe_and_band_fmts_render() {
        for (tag, wireframe) in [
            ("surfaceChart", "0"),
            ("surface3DChart", "1"),
            ("surface3DChart", "0"),
        ] {
            let xml = format!(
                r#"<c:chartSpace xmlns:c="{C_NS}" xmlns:a="{A_NS}">
  <c:chart><c:plotArea>
    <{tag}>
      <c:wireframe val="{wireframe}"/>
      <c:bandFmts>
        <c:bandFmt><c:idx val="0"/><c:spPr><a:solidFill><a:srgbClr val="1E3A8A"/></a:solidFill></c:spPr></c:bandFmt>
        <c:bandFmt><c:idx val="1"/><c:spPr><a:solidFill><a:srgbClr val="F59E0B"/></a:solidFill></c:spPr></c:bandFmt>
      </c:bandFmts>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:tx><c:v>Row1</c:v></c:tx>
        <c:cat><c:strLit><c:ptCount val="3"/>
          <c:pt idx="0"><c:v>X1</c:v></c:pt><c:pt idx="1"><c:v>X2</c:v></c:pt><c:pt idx="2"><c:v>X3</c:v></c:pt>
        </c:strLit></c:cat>
        <c:val><c:numLit><c:ptCount val="3"/>
          <c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>40</c:v></c:pt><c:pt idx="2"><c:v>25</c:v></c:pt>
        </c:numLit></c:val>
      </c:ser>
      <c:ser><c:idx val="1"/><c:order val="1"/>
        <c:tx><c:v>Row2</c:v></c:tx>
        <c:val><c:numLit><c:ptCount val="3"/>
          <c:pt idx="0"><c:v>20</c:v></c:pt><c:pt idx="1"><c:v>60</c:v></c:pt><c:pt idx="2"><c:v>35</c:v></c:pt>
        </c:numLit></c:val>
      </c:ser>
      <c:axId val="1"/><c:axId val="2"/>
    </{tag}>
    <c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/></c:catAx>
    <c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="l"/></c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
            );
            let shapes = first_drawing_shapes(Some(&xml), "rIdChart");
            let cells: Vec<&DiagramShapeBox> = if tag == "surface3DChart" {
                shapes.iter().filter(|s| s.vector_path.is_some()).collect()
            } else {
                shapes
                    .iter()
                    .filter(|s| s.fill_color.is_some() || s.stroke_color.is_some())
                    .collect()
            };
            assert!(!cells.is_empty(), "tag={tag} wf={wireframe}");
            if wireframe == "1" {
                assert!(
                    cells
                        .iter()
                        .all(|s| s.fill_color.is_none() || s.stroke_color.is_some())
                );
            } else {
                assert!(cells.iter().any(|s| s.fill_color.is_some()));
            }
        }
    }

    #[test]
    fn of_pie_chart_supports_pie_bar_split_types_and_ser_lines() {
        let xml_pie = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart><c:plotArea>
    <c:ofPieChart>
      <c:ofPieType val="pie"/>
      <c:splitType val="pos"/><c:splitPos val="2"/><c:secondPieSize val="60"/>
      <c:serLines/>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:cat><c:strLit><c:ptCount val="4"/>
          <c:pt idx="0"><c:v>MainA</c:v></c:pt><c:pt idx="1"><c:v>MainB</c:v></c:pt>
          <c:pt idx="2"><c:v>SubC</c:v></c:pt><c:pt idx="3"><c:v>SubD</c:v></c:pt>
        </c:strLit></c:cat>
        <c:val><c:numLit><c:ptCount val="4"/>
          <c:pt idx="0"><c:v>50</c:v></c:pt><c:pt idx="1"><c:v>30</c:v></c:pt>
          <c:pt idx="2"><c:v>12</c:v></c:pt><c:pt idx="3"><c:v>8</c:v></c:pt>
        </c:numLit></c:val>
      </c:ser>
    </c:ofPieChart>
  </c:plotArea></c:chart>
</c:chartSpace>"#
        );
        let shapes_pie = first_drawing_shapes(Some(&xml_pie), "rIdChart");
        let wedges: Vec<&DiagramShapeBox> = shapes_pie
            .iter()
            .filter(|s| s.fill_color.is_some() && s.vector_path.is_some())
            .collect();
        // 2 main slices + 1 "Other" slice + 2 secondary slices = 5 wedges.
        assert!(
            wedges.len() >= 5,
            "expected >= 5 wedges, got {}",
            wedges.len()
        );
        let left_wedges = wedges.iter().filter(|w| w.rect.center().x < 220.0).count();
        let right_wedges = wedges.iter().filter(|w| w.rect.center().x >= 220.0).count();
        assert!(left_wedges >= 2 && right_wedges >= 2);
        // Connecting tangent lines (`serLines`).
        let connectors = shapes_pie
            .iter()
            .filter(|s| {
                s.fill_color.is_none() && s.vector_path.is_some() && s.stroke_color.is_some()
            })
            .count();
        assert!(
            connectors >= 2,
            "expected 2 serLines connectors, got {connectors}"
        );

        // Bar-of-pie with custom split indices.
        let xml_bar = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart><c:plotArea>
    <c:ofPieChart>
      <c:ofPieType val="bar"/>
      <c:splitType val="cust"/>
      <c:custSplit><c:secondPiePt val="1"/><c:secondPiePt val="3"/></c:custSplit>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:val><c:numLit><c:ptCount val="4"/>
          <c:pt idx="0"><c:v>40</c:v></c:pt><c:pt idx="1"><c:v>15</c:v></c:pt>
          <c:pt idx="2"><c:v>35</c:v></c:pt><c:pt idx="3"><c:v>10</c:v></c:pt>
        </c:numLit></c:val>
      </c:ser>
    </c:ofPieChart>
  </c:plotArea></c:chart>
</c:chartSpace>"#
        );
        let shapes_bar = first_drawing_shapes(Some(&xml_bar), "rIdChart");
        let stacked_bars = shapes_bar
            .iter()
            .filter(|s| s.fill_color.is_some() && s.vector_path.is_none() && s.rect.x0 > 180.0)
            .count();
        assert_eq!(stacked_bars, 2, "expected 2 stacked secondary bar segments");
    }

    #[test]
    fn doughnut_emits_true_hole_cutout_paths_with_opposite_winding() {
        // Single-value 360deg doughnut slice checks outer CW + inner CCW contour under NonZero.
        let xml_full = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart><c:plotArea>
    <c:doughnutChart>
      <c:holeSize val="60"/>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:val><c:numLit><c:ptCount val="1"/><c:pt idx="0"><c:v>100</c:v></c:pt></c:numLit></c:val>
      </c:ser>
    </c:doughnutChart>
  </c:plotArea></c:chart>
</c:chartSpace>"#
        );
        let shapes_full = first_drawing_shapes(Some(&xml_full), "rIdChart");
        let full_ring = shapes_full
            .iter()
            .find(|s| s.fill_color.is_some() && s.vector_path.is_some())
            .expect("doughnut full ring shape");
        let path = full_ring.vector_path.as_ref().unwrap();
        assert_eq!(
            count_subpaths(path),
            2,
            "360deg ring must use outer+inner dual subpaths"
        );
        assert!(signed_polygon_area_of_first_subpath(path).abs() > 100.0);

        // Multi-slice + multi-ring doughnut with holeSize=25.
        let xml_multi = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart><c:plotArea>
    <c:doughnutChart>
      <c:holeSize val="25"/>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:val><c:numLit><c:ptCount val="3"/>
          <c:pt idx="0"><c:v>30</c:v></c:pt><c:pt idx="1"><c:v>40</c:v></c:pt><c:pt idx="2"><c:v>30</c:v></c:pt>
        </c:numLit></c:val>
      </c:ser>
      <c:ser><c:idx val="1"/><c:order val="1"/>
        <c:val><c:numLit><c:ptCount val="2"/>
          <c:pt idx="0"><c:v>50</c:v></c:pt><c:pt idx="1"><c:v>50</c:v></c:pt>
        </c:numLit></c:val>
      </c:ser>
    </c:doughnutChart>
  </c:plotArea></c:chart>
</c:chartSpace>"#
        );
        let shapes_multi = first_drawing_shapes(Some(&xml_multi), "rIdChart");
        let slice_paths = shapes_multi
            .iter()
            .filter(|s| s.fill_color.is_some() && s.vector_path.is_some())
            .count();
        assert_eq!(slice_paths, 5, "expected 3 + 2 annular doughnut slices");
    }

    #[test]
    fn bubble_chart_scales_radii_and_handles_negative_bubbles() {
        let make_xml = |show_neg: &str| {
            format!(
                r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart><c:plotArea>
    <c:bubbleChart>
      <c:bubbleScale val="150"/>
      <c:sizeRepresents val="area"/>
      <c:showNegBubbles val="{show_neg}"/>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:xVal><c:numLit><c:ptCount val="3"/>
          <c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>20</c:v></c:pt><c:pt idx="2"><c:v>30</c:v></c:pt>
        </c:numLit></c:xVal>
        <c:yVal><c:numLit><c:ptCount val="3"/>
          <c:pt idx="0"><c:v>5</c:v></c:pt><c:pt idx="1"><c:v>15</c:v></c:pt><c:pt idx="2"><c:v>10</c:v></c:pt>
        </c:numLit></c:yVal>
        <c:bubbleSize><c:numLit><c:ptCount val="3"/>
          <c:pt idx="0"><c:v>4</c:v></c:pt><c:pt idx="1"><c:v>36</c:v></c:pt><c:pt idx="2"><c:v>-16</c:v></c:pt>
        </c:numLit></c:bubbleSize>
      </c:ser>
      <c:axId val="1"/><c:axId val="2"/>
    </c:bubbleChart>
    <c:valAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/></c:valAx>
    <c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="l"/></c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
            )
        };
        let hidden_neg = first_drawing_shapes(Some(&make_xml("0")), "rIdChart");
        let hidden_bubbles: Vec<&DiagramShapeBox> = hidden_neg
            .iter()
            .filter(|s| s.fill_color.is_some() && s.vector_path.is_some())
            .collect();
        assert_eq!(
            hidden_bubbles.len(),
            2,
            "negative bubble hidden when showNegBubbles=0"
        );
        assert!(hidden_bubbles[1].rect.width() > hidden_bubbles[0].rect.width() * 2.0);

        let shown_neg = first_drawing_shapes(Some(&make_xml("1")), "rIdChart");
        let neg_bubble = shown_neg
            .iter()
            .filter(|s| {
                s.fill_color == Some(RgbColor::new(255, 255, 255))
                    && s.stroke_color.is_some()
                    && s.vector_path.is_some()
            })
            .count();
        assert_eq!(
            neg_bubble, 1,
            "negative bubble rendered white-filled with stroke when showNegBubbles=1"
        );
        let total_shown_bubbles = shown_neg
            .iter()
            .filter(|s| s.fill_color.is_some() && s.vector_path.is_some())
            .count();
        assert_eq!(
            total_shown_bubbles, 3,
            "expected 2 positive + 1 negative bubble"
        );
    }

    #[test]
    fn area_percent_stacked_and_isometric_3d_charts_render() {
        let pct_xml = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart><c:plotArea>
    <c:areaChart>
      <c:grouping val="percentStacked"/>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:val><c:numLit><c:ptCount val="3"/>
          <c:pt idx="0"><c:v>25</c:v></c:pt><c:pt idx="1"><c:v>50</c:v></c:pt><c:pt idx="2"><c:v>75</c:v></c:pt>
        </c:numLit></c:val>
      </c:ser>
      <c:ser><c:idx val="1"/><c:order val="1"/>
        <c:val><c:numLit><c:ptCount val="3"/>
          <c:pt idx="0"><c:v>75</c:v></c:pt><c:pt idx="1"><c:v>50</c:v></c:pt><c:pt idx="2"><c:v>25</c:v></c:pt>
        </c:numLit></c:val>
      </c:ser>
      <c:axId val="1"/><c:axId val="2"/>
    </c:areaChart>
    <c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/></c:catAx>
    <c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="l"/></c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
        );
        let pct_shapes = first_drawing_shapes(Some(&pct_xml), "rIdChart");
        let pct_texts = collect_texts(&pct_shapes);
        assert!(
            pct_texts.iter().any(|t| t == "100"),
            "expected 0..100 domain on percentStacked"
        );
        let area_polys = pct_shapes
            .iter()
            .filter(|s| s.fill_color.is_some() && s.vector_path.is_some())
            .count();
        assert_eq!(area_polys, 2);

        for tag in ["bar3DChart", "line3DChart", "area3DChart", "pie3DChart"] {
            let xml_3d = format!(
                r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart>
    <c:view3D><c:rotX val="20"/><c:rotY val="25"/><c:perspective val="15"/></c:view3D>
    <c:plotArea>
      <{tag}>
        <c:ser><c:idx val="0"/><c:order val="0"/>
          <c:cat><c:strLit><c:ptCount val="3"/>
            <c:pt idx="0"><c:v>A</c:v></c:pt><c:pt idx="1"><c:v>B</c:v></c:pt><c:pt idx="2"><c:v>C</c:v></c:pt>
          </c:strLit></c:cat>
          <c:val><c:numLit><c:ptCount val="3"/>
            <c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>30</c:v></c:pt><c:pt idx="2"><c:v>20</c:v></c:pt>
          </c:numLit></c:val>
        </c:ser>
        <c:axId val="1"/><c:axId val="2"/>
      </{tag}>
      <c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/></c:catAx>
      <c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="l"/></c:valAx>
    </c:plotArea>
  </c:chart>
</c:chartSpace>"#
            );
            let shapes = first_drawing_shapes(Some(&xml_3d), "rIdChart");
            let filled_polys = shapes
                .iter()
                .filter(|s| s.fill_color.is_some() && s.vector_path.is_some())
                .count();
            assert!(
                filled_polys >= 3,
                "{tag} emitted only {filled_polys} 3D faces"
            );
        }
    }

    #[test]
    fn data_labels_error_bars_trendlines_and_nine_markers_render() {
        let symbols = [
            "diamond", "square", "triangle", "x", "star", "plus", "dash", "dot", "circle",
        ];
        let mut series_xml = String::new();
        for (i, sym) in symbols.iter().enumerate() {
            let y = 10 + i * 3;
            series_xml.push_str(&format!(
                r#"<c:ser><c:idx val="{i}"/><c:order val="{i}"/>
                  <c:marker><c:symbol val="{sym}"/><c:size val="6"/></c:marker>
                  <c:xVal><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>1</c:v></c:pt><c:pt idx="1"><c:v>2</c:v></c:pt></c:numLit></c:xVal>
                  <c:yVal><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>{y}</c:v></c:pt><c:pt idx="1"><c:v>{}</c:v></c:pt></c:numLit></c:yVal>
                </c:ser>"#,
                y + 2
            ));
        }
        let xml_markers = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart><c:plotArea>
    <c:scatterChart>{series_xml}<c:axId val="1"/><c:axId val="2"/></c:scatterChart>
    <c:valAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/></c:valAx>
    <c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="l"/></c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
        );
        let marker_shapes = first_drawing_shapes(Some(&xml_markers), "rIdChart");
        let small_markers = marker_shapes
            .iter()
            .filter(|s| {
                s.vector_path.is_some() && s.rect.width() <= 10.0 && s.rect.height() <= 10.0
            })
            .count();
        assert!(
            small_markers >= 18,
            "expected >= 18 marker shapes across 9 symbols, got {small_markers}"
        );

        // Trendlines, ErrorBars, and DataLabels with delete + leader lines.
        let xml_embellished = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart><c:plotArea>
    <c:lineChart>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:tx><c:v>Observed</c:v></c:tx>
        <c:dLbls>
          <c:showVal val="1"/><c:showCatName val="1"/><c:showLeaderLines val="1"/><c:dLblPos val="t"/>
          <c:dLbl><c:idx val="1"/><c:delete val="1"/></c:dLbl>
        </c:dLbls>
        <c:errBars><c:errDir val="y"/><c:errBarType val="both"/><c:errValType val="fixedVal"/><c:val val="4"/></c:errBars>
        <c:errBars><c:errDir val="y"/><c:errBarType val="plus"/><c:errValType val="percentage"/><c:val val="10"/></c:errBars>
        <c:errBars><c:errDir val="x"/><c:errBarType val="both"/><c:errValType val="stdDev"/><c:val val="1"/></c:errBars>
        <c:errBars><c:errDir val="y"/><c:errBarType val="minus"/><c:errValType val="stdErr"/></c:errBars>
        <c:errBars><c:errDir val="y"/><c:errBarType val="both"/><c:errValType val="cust"/>
          <c:plus><c:numLit><c:ptCount val="5"/><c:pt idx="0"><c:v>2</c:v></c:pt><c:pt idx="1"><c:v>3</c:v></c:pt><c:pt idx="2"><c:v>2</c:v></c:pt><c:pt idx="3"><c:v>4</c:v></c:pt><c:pt idx="4"><c:v>1</c:v></c:pt></c:numLit></c:plus>
          <c:minus><c:numLit><c:ptCount val="5"/><c:pt idx="0"><c:v>1</c:v></c:pt><c:pt idx="1"><c:v>2</c:v></c:pt><c:pt idx="2"><c:v>1</c:v></c:pt><c:pt idx="3"><c:v>2</c:v></c:pt><c:pt idx="4"><c:v>1</c:v></c:pt></c:numLit></c:minus>
        </c:errBars>
        <c:trendline><c:trendlineType val="linear"/><c:forward val="1"/><c:backward val="0.5"/><c:intercept val="5"/><c:dispEq val="1"/><c:dispRSqr val="1"/></c:trendline>
        <c:trendline><c:trendlineType val="exp"/></c:trendline>
        <c:trendline><c:trendlineType val="log"/></c:trendline>
        <c:trendline><c:trendlineType val="poly"/><c:order val="3"/></c:trendline>
        <c:trendline><c:trendlineType val="power"/></c:trendline>
        <c:trendline><c:trendlineType val="movingAvg"/><c:period val="2"/></c:trendline>
        <c:cat><c:strLit><c:ptCount val="5"/>
          <c:pt idx="0"><c:v>P1</c:v></c:pt><c:pt idx="1"><c:v>P2</c:v></c:pt>
          <c:pt idx="2"><c:v>P3</c:v></c:pt><c:pt idx="3"><c:v>P4</c:v></c:pt><c:pt idx="4"><c:v>P5</c:v></c:pt>
        </c:strLit></c:cat>
        <c:val><c:numLit><c:ptCount val="5"/>
          <c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>22</c:v></c:pt>
          <c:pt idx="2"><c:v>35</c:v></c:pt><c:pt idx="3"><c:v>52</c:v></c:pt><c:pt idx="4"><c:v>80</c:v></c:pt>
        </c:numLit></c:val>
      </c:ser>
      <c:axId val="1"/><c:axId val="2"/>
    </c:lineChart>
    <c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/></c:catAx>
    <c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="l"/></c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
        );
        let shapes = first_drawing_shapes(Some(&xml_embellished), "rIdChart");
        let texts = collect_texts(&shapes);
        assert!(
            texts
                .iter()
                .any(|t| t.contains("y =") && t.contains("R² =")),
            "missing trendline eq/R2: {texts:?}"
        );
        assert!(texts.iter().any(|t| t.contains("P1") && t.contains("10")));
        // Point index 1 ("P2, 22") deleted via <c:dLbl><c:idx val="1"/><c:delete val="1"/></c:dLbl>.
        assert!(
            !texts.iter().any(|t| t.contains("P2") && t.contains("22")),
            "deleted label should be omitted"
        );
        let dashed_trendlines = shapes
            .iter()
            .filter(|s| s.stroke_dash == ShapeStrokeDash::Dash && s.vector_path.is_some())
            .count();
        assert!(
            dashed_trendlines >= 6,
            "expected dashed trendlines, got {dashed_trendlines}"
        );
    }

    #[test]
    fn logarithmic_and_reversed_axes_and_minor_gridlines_work() {
        let xml = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart><c:plotArea>
    <c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:cat><c:strLit><c:ptCount val="2"/>
          <c:pt idx="0"><c:v>FirstCat</c:v></c:pt><c:pt idx="1"><c:v>SecondCat</c:v></c:pt>
        </c:strLit></c:cat>
        <c:val><c:numLit><c:ptCount val="2"/>
          <c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>100</c:v></c:pt>
        </c:numLit></c:val>
      </c:ser>
      <c:axId val="1"/><c:axId val="2"/>
    </c:barChart>
    <c:catAx><c:axId val="1"/><c:scaling><c:orientation val="maxMin"/></c:scaling><c:axPos val="b"/></c:catAx>
    <c:valAx><c:axId val="2"/>
      <c:scaling><c:logBase val="10"/><c:orientation val="maxMin"/><c:min val="1"/><c:max val="1000"/></c:scaling>
      <c:axPos val="l"/><c:majorGridlines/><c:minorGridlines/>
    </c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
        );
        let shapes = first_drawing_shapes(Some(&xml), "rIdChart");
        let y_of = |label: &str| {
            shapes
                .iter()
                .find(|s| shape_text(s) == label)
                .map(|s| s.rect.center().y)
                .unwrap_or_else(|| panic!("missing tick {label}"))
        };
        let y1 = y_of("1");
        let y10 = y_of("10");
        let y100 = y_of("100");
        let y1000 = y_of("1000");
        // Reversed Y axis: 1 is at top (smallest y), 1000 at bottom (largest y), evenly spaced on log10 scale!
        assert!(y1 < y10 && y10 < y100 && y100 < y1000);
        assert!(
            ((y100 - y10) - (y10 - y1)).abs() < 4.0,
            "log spacing mismatch"
        );
        // Reversed catAx: FirstCat is to the right of SecondCat.
        let x_first = shapes
            .iter()
            .find(|s| shape_text(s) == "FirstCat")
            .unwrap()
            .rect
            .center()
            .x;
        let x_second = shapes
            .iter()
            .find(|s| shape_text(s) == "SecondCat")
            .unwrap()
            .rect
            .center()
            .x;
        assert!(
            x_first > x_second,
            "reversed catAx should invert category order"
        );
        // Minor gridlines across 3 log10 decades (2..=9, 20..=90, 200..=900) = 24 light thin lines.
        let minor_lines = shapes
            .iter()
            .filter(|s| {
                s.vector_path.is_some()
                    && s.stroke_color == Some(RgbColor::new(238, 238, 238))
                    && (s.stroke_width_pt - 0.5).abs() < 1e-6
            })
            .count();
        assert_eq!(
            minor_lines, 24,
            "expected 24 log10 minor gridlines, got {minor_lines}"
        );
    }

    #[test]
    fn chart_ex_renders_all_six_types_via_mce_and_c16r2() {
        let mce_graphic = format!(
            r#"<a:graphicData uri="{C_NS}">
  <mc:AlternateContent>
    <mc:Choice Requires="cx1"><cx1:chart r:id="rIdCx1"/></mc:Choice>
    <mc:Fallback><c:chart r:id="rIdMissingFallback"/></mc:Fallback>
  </mc:AlternateContent>
</a:graphicData>"#
        );

        let wf_xml = format!(
            r#"<cx:chartSpace xmlns:cx="{CX_NS}">
  <cx:chartData><cx:data id="0">
    <cx:strDim type="cat"><cx:lvl ptCount="4">
      <cx:pt idx="0">Start</cx:pt><cx:pt idx="1">Add</cx:pt><cx:pt idx="2">Cost</cx:pt><cx:pt idx="3">Net</cx:pt>
    </cx:lvl></cx:strDim>
    <cx:numDim type="val"><cx:lvl ptCount="4">
      <cx:pt idx="0">100</cx:pt><cx:pt idx="1">40</cx:pt><cx:pt idx="2">-30</cx:pt><cx:pt idx="3">110</cx:pt>
    </cx:lvl></cx:numDim>
  </cx:data></cx:chartData>
  <cx:chart>
    <cx:title><cx:tx><cx:txData><cx:v>Cashflow Waterfall</cx:v></cx:txData></cx:tx></cx:title>
    <cx:plotArea><cx:plotAreaRegion>
      <cx:series layoutId="waterfall"><cx:dataId val="0"/>
        <cx:layoutPr><cx:subtotals><cx:idx val="0"/><cx:idx val="3"/></cx:subtotals></cx:layoutPr>
      </cx:series>
    </cx:plotAreaRegion>
      <cx:axis id="1"><cx:catScaling/></cx:axis>
      <cx:axis id="2"><cx:valScaling/></cx:axis>
    </cx:plotArea>
  </cx:chart>
</cx:chartSpace>"#
        );
        let wf_pkg = build_custom_drawing_pkg(
            &mce_graphic,
            "/word/charts/chartEx1.xml",
            REL_TYPE_CHART_EX,
            "charts/chartEx1.xml",
            "rIdCx1",
            &wf_xml,
        );
        let wf_shapes = extract_shapes(&wf_pkg);
        let wf_texts = collect_texts(&wf_shapes);
        assert!(wf_texts.iter().any(|t| t == "Cashflow Waterfall"));
        assert!(wf_texts.iter().any(|t| t == "Start"));
        assert!(
            wf_shapes
                .iter()
                .any(|s| s.stroke_dash == ShapeStrokeDash::Dash && s.vector_path.is_some()),
            "missing waterfall connector"
        );

        // Direct c16r2:chart binding for treemap, sunburst, histogram, boxWhisker, funnel.
        let c16r2_graphic =
            format!(r#"<a:graphicData uri="{CX_NS}"><c16r2:chart r:id="rIdCx2"/></a:graphicData>"#);

        let treemap_xml = format!(
            r#"<cx:chartSpace xmlns:cx="{CX_NS}">
  <cx:chartData><cx:data id="0">
    <cx:strDim type="cat">
      <cx:lvl ptCount="3"><cx:pt idx="0">Tech</cx:pt><cx:pt idx="2">Retail</cx:pt></cx:lvl>
      <cx:lvl ptCount="3"><cx:pt idx="0">Cloud</cx:pt><cx:pt idx="1">AI</cx:pt><cx:pt idx="2">Online</cx:pt></cx:lvl>
    </cx:strDim>
    <cx:numDim type="size"><cx:lvl ptCount="3"><cx:pt idx="0">50</cx:pt><cx:pt idx="1">30</cx:pt><cx:pt idx="2">20</cx:pt></cx:lvl></cx:numDim>
  </cx:data></cx:chartData>
  <cx:chart><cx:plotArea><cx:plotAreaRegion>
    <cx:series layoutId="treemap"><cx:dataId val="0"/></cx:series>
  </cx:plotAreaRegion></cx:plotArea></cx:chart>
</cx:chartSpace>"#
        );
        let tm_shapes = extract_shapes(&build_custom_drawing_pkg(
            &c16r2_graphic,
            "/word/charts/chartEx2.xml",
            REL_TYPE_CHART_EX,
            "charts/chartEx2.xml",
            "rIdCx2",
            &treemap_xml,
        ));
        let tm_texts = collect_texts(&tm_shapes);
        assert!(tm_texts.iter().any(|t| t == "Tech") && tm_texts.iter().any(|t| t == "Cloud"));

        let sunburst_xml = treemap_xml.replace(r#"layoutId="treemap""#, r#"layoutId="sunburst""#);
        let sb_shapes = extract_shapes(&build_custom_drawing_pkg(
            &c16r2_graphic,
            "/word/charts/chartEx2.xml",
            REL_TYPE_CHART_EX,
            "charts/chartEx2.xml",
            "rIdCx2",
            &sunburst_xml,
        ));
        assert!(
            sb_shapes
                .iter()
                .filter(|s| s.fill_color.is_some() && s.vector_path.is_some())
                .count()
                >= 5
        );

        let histogram_xml = format!(
            r#"<cx:chartSpace xmlns:cx="{CX_NS}">
  <cx:chartData><cx:data id="0">
    <cx:numDim type="val"><cx:lvl ptCount="6">
      <cx:pt idx="0">1</cx:pt><cx:pt idx="1">4</cx:pt><cx:pt idx="2">11</cx:pt>
      <cx:pt idx="3">14</cx:pt><cx:pt idx="4">18</cx:pt><cx:pt idx="5">25</cx:pt>
    </cx:lvl></cx:numDim>
  </cx:data></cx:chartData>
  <cx:chart><cx:plotArea><cx:plotAreaRegion>
    <cx:series layoutId="histogram"><cx:dataId val="0"/>
      <cx:layoutPr><cx:binning intervalClosed="l"><cx:binSize>10</cx:binSize><cx:underflow>5</cx:underflow><cx:overflow>20</cx:overflow></cx:binning></cx:layoutPr>
    </cx:series>
  </cx:plotAreaRegion></cx:plotArea></cx:chart>
</cx:chartSpace>"#
        );
        let hist_shapes = extract_shapes(&build_custom_drawing_pkg(
            &c16r2_graphic,
            "/word/charts/chartEx2.xml",
            REL_TYPE_CHART_EX,
            "charts/chartEx2.xml",
            "rIdCx2",
            &histogram_xml,
        ));
        assert!(
            hist_shapes
                .iter()
                .filter(|s| s.fill_color.is_some())
                .count()
                >= 3
        );

        let box_xml = format!(
            r#"<cx:chartSpace xmlns:cx="{CX_NS}">
  <cx:chartData><cx:data id="0">
    <cx:strDim type="cat"><cx:lvl ptCount="6">
      <cx:pt idx="0">Alpha</cx:pt><cx:pt idx="1">Alpha</cx:pt><cx:pt idx="2">Alpha</cx:pt>
      <cx:pt idx="3">Alpha</cx:pt><cx:pt idx="4">Alpha</cx:pt><cx:pt idx="5">Alpha</cx:pt>
    </cx:lvl></cx:strDim>
    <cx:numDim type="val"><cx:lvl ptCount="6">
      <cx:pt idx="0">10</cx:pt><cx:pt idx="1">12</cx:pt><cx:pt idx="2">14</cx:pt>
      <cx:pt idx="3">16</cx:pt><cx:pt idx="4">18</cx:pt><cx:pt idx="5">80</cx:pt>
    </cx:lvl></cx:numDim>
  </cx:data></cx:chartData>
  <cx:chart><cx:plotArea><cx:plotAreaRegion>
    <cx:series layoutId="boxWhisker"><cx:dataId val="0"/>
      <cx:layoutPr>
        <cx:statistics quartileMethod="inclusive"/>
        <cx:visibility showMeanLine="1" showMeanMarker="1" showOutliers="1" showInnerPoints="1"/>
      </cx:layoutPr>
    </cx:series>
  </cx:plotAreaRegion></cx:plotArea></cx:chart>
</cx:chartSpace>"#
        );
        let bw_shapes = extract_shapes(&build_custom_drawing_pkg(
            &c16r2_graphic,
            "/word/charts/chartEx2.xml",
            REL_TYPE_CHART_EX,
            "charts/chartEx2.xml",
            "rIdCx2",
            &box_xml,
        ));
        assert!(
            bw_shapes.iter().any(|s| s.vector_path.is_some()),
            "expected box/whisker geometry"
        );
        assert!(collect_texts(&bw_shapes).iter().any(|t| t == "Alpha"));

        let funnel_xml = format!(
            r#"<cx:chartSpace xmlns:cx="{CX_NS}">
  <cx:chartData><cx:data id="0">
    <cx:strDim type="cat"><cx:lvl ptCount="3">
      <cx:pt idx="0">Leads</cx:pt><cx:pt idx="1">Qualified</cx:pt><cx:pt idx="2">Closed</cx:pt>
    </cx:lvl></cx:strDim>
    <cx:numDim type="val"><cx:lvl ptCount="3">
      <cx:pt idx="0">1000</cx:pt><cx:pt idx="1">400</cx:pt><cx:pt idx="2">120</cx:pt>
    </cx:lvl></cx:numDim>
  </cx:data></cx:chartData>
  <cx:chart><cx:plotArea><cx:plotAreaRegion>
    <cx:series layoutId="funnel"><cx:dataId val="0"/></cx:series>
  </cx:plotAreaRegion></cx:plotArea></cx:chart>
</cx:chartSpace>"#
        );
        let funnel_shapes = extract_shapes(&build_custom_drawing_pkg(
            &c16r2_graphic,
            "/word/charts/chartEx2.xml",
            REL_TYPE_CHART_EX,
            "charts/chartEx2.xml",
            "rIdCx2",
            &funnel_xml,
        ));
        let trapezoids: Vec<&DiagramShapeBox> = funnel_shapes
            .iter()
            .filter(|s| s.fill_color.is_some() && s.vector_path.is_some())
            .collect();
        assert_eq!(trapezoids.len(), 3, "expected 3 funnel trapezoid stages");
        assert!(trapezoids[0].rect.width() > trapezoids[2].rect.width());
    }

    #[test]
    fn hostile_chart_inputs_never_panic_or_exceed_bounds() {
        let hostile_xml = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart><c:plotArea>
    <c:lineChart>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:trendline><c:trendlineType val="poly"/><c:order val="6"/></c:trendline>
        <c:trendline><c:trendlineType val="log"/></c:trendline>
        <c:trendline><c:trendlineType val="power"/></c:trendline>
        <c:errBars><c:errDir val="y"/><c:errBarType val="both"/><c:errValType val="stdDev"/><c:val val="0"/></c:errBars>
        <c:cat><c:strLit><c:ptCount val="4"/>
          <c:pt idx="0"><c:v>A</c:v></c:pt><c:pt idx="1"><c:v>B</c:v></c:pt>
          <c:pt idx="2"><c:v>C</c:v></c:pt><c:pt idx="3"><c:v>D</c:v></c:pt>
        </c:strLit></c:cat>
        <c:val><c:numLit><c:ptCount val="4"/>
          <c:pt idx="0"><c:v>NaN</c:v></c:pt><c:pt idx="1"><c:v>inf</c:v></c:pt>
          <c:pt idx="2"><c:v>-5</c:v></c:pt><c:pt idx="3"><c:v>0</c:v></c:pt>
        </c:numLit></c:val>
      </c:ser>
      <c:axId val="1"/><c:axId val="2"/>
    </c:lineChart>
    <c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/></c:catAx>
    <c:valAx><c:axId val="2"/><c:scaling><c:logBase val="1"/></c:scaling><c:axPos val="l"/></c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
        );
        let shapes = first_drawing_shapes(Some(&hostile_xml), "rIdChart");
        assert!(shapes.len() < 4096);
        for s in &shapes {
            assert!(s.rect.x0.is_finite() && s.rect.y0.is_finite());
            assert!(s.rect.x1.is_finite() && s.rect.y1.is_finite());
        }
        let pkg = build_chart_pkg(Some(&hostile_xml), "rIdChart");
        assert!(!extract_shapes(&pkg).is_empty());
    }

    #[test]
    fn reversed_horizontal_clustered_and_stacked_bars_align_error_bars_and_trendlines() {
        let horz_clustered = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart><c:plotArea>
    <c:barChart><c:barDir val="bar"/><c:grouping val="clustered"/>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:errBars><c:errDir val="y"/><c:errBarType val="both"/><c:errValType val="fixedVal"/><c:val val="5"/></c:errBars>
        <c:trendline><c:trendlineType val="linear"/></c:trendline>
        <c:cat><c:strLit><c:ptCount val="2"/><c:pt idx="0"><c:v>Cat0</c:v></c:pt><c:pt idx="1"><c:v>Cat1</c:v></c:pt></c:strLit></c:cat>
        <c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>20</c:v></c:pt><c:pt idx="1"><c:v>40</c:v></c:pt></c:numLit></c:val>
      </c:ser>
      <c:ser><c:idx val="1"/><c:order val="1"/>
        <c:errBars><c:errDir val="y"/><c:errBarType val="both"/><c:errValType val="fixedVal"/><c:val val="5"/></c:errBars>
        <c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>30</c:v></c:pt><c:pt idx="1"><c:v>50</c:v></c:pt></c:numLit></c:val>
      </c:ser>
      <c:axId val="1"/><c:axId val="2"/>
    </c:barChart>
    <c:catAx><c:axId val="1"/><c:scaling><c:orientation val="maxMin"/></c:scaling><c:axPos val="l"/></c:catAx>
    <c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="b"/></c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
        );
        let h_shapes = first_drawing_shapes(Some(&horz_clustered), "rIdChart");
        let bars: Vec<&DiagramShapeBox> = h_shapes
            .iter()
            .filter(|s| {
                s.fill_color.is_some()
                    && s.fill_color != Some(RgbColor::new(255, 255, 255))
                    && s.vector_path.is_none()
            })
            .collect();
        assert_eq!(bars.len(), 4);
        // Cat0 series 0 vs series 1 occupy distinct Y rows (and Cat0 is BELOW Cat1 because reversed).
        assert!(bars[0].rect.center().y > bars[2].rect.center().y);
        assert!((bars[0].rect.center().y - bars[1].rect.center().y).abs() > 4.0);
        // Every bar right edge has a horizontal error bar centered right on that bar's sub-row Y.
        let err_strokes: Vec<&DiagramShapeBox> = h_shapes
            .iter()
            .filter(|s| {
                s.vector_path.is_some()
                    && s.fill_color.is_none()
                    && s.stroke_dash == ShapeStrokeDash::Solid
                    && s.rect.width() > 6.0
                    && s.rect.height() < 14.0
            })
            .collect();
        for bar in &bars {
            assert!(
                err_strokes.iter().any(|e| {
                    (e.rect.center().y - bar.rect.center().y).abs() < 1.5
                        && (e.rect.height() - 6.0).abs() < 0.5
                }),
                "missing horizontal error bar with 6pt vertical caps aligned to bar at y={}",
                bar.rect.center().y
            );
        }
        // Linear trendline starts near reversed Cat0 sub-bar (bottom half) and ends near Cat1 (top half).
        let tl = h_shapes
            .iter()
            .find(|s| s.stroke_dash == ShapeStrokeDash::Dash && s.vector_path.is_some())
            .expect("horizontal linear trendline");
        assert!(tl.rect.center().y > h_shapes[0].rect.center().y - 60.0);

        // Stacked column bar chart: Series 1 error bar must sit around cumulative top (20 + 60 = 80), NOT 60!
        let stacked_col = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart><c:plotArea>
    <c:barChart><c:barDir val="col"/><c:grouping val="stacked"/>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:cat><c:strLit><c:ptCount val="2"/><c:pt idx="0"><c:v>A</c:v></c:pt><c:pt idx="1"><c:v>B</c:v></c:pt></c:strLit></c:cat>
        <c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>20</c:v></c:pt><c:pt idx="1"><c:v>30</c:v></c:pt></c:numLit></c:val>
      </c:ser>
      <c:ser><c:idx val="1"/><c:order val="1"/>
        <c:errBars><c:errDir val="y"/><c:errBarType val="both"/><c:errValType val="fixedVal"/><c:val val="5"/></c:errBars>
        <c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>60</c:v></c:pt><c:pt idx="1"><c:v>50</c:v></c:pt></c:numLit></c:val>
      </c:ser>
      <c:axId val="1"/><c:axId val="2"/>
    </c:barChart>
    <c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/></c:catAx>
    <c:valAx><c:axId val="2"/><c:scaling><c:min val="0"/><c:max val="100"/></c:scaling><c:axPos val="l"/></c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
        );
        let s_shapes = first_drawing_shapes(Some(&stacked_col), "rIdChart");
        let top_bar_0 = s_shapes
            .iter()
            .filter(|s| {
                s.fill_color.is_some()
                    && s.fill_color != Some(RgbColor::new(255, 255, 255))
                    && s.vector_path.is_none()
            })
            .nth(1)
            .expect("stacked top bar 0");
        let stack_err = s_shapes
            .iter()
            .find(|s| {
                s.vector_path.is_some()
                    && s.fill_color.is_none()
                    && s.rect.height() > 5.0
                    && s.rect.width() <= 8.0
                    && (s.rect.center().x - top_bar_0.rect.center().x).abs() < 2.0
            })
            .expect("stacked series 1 error bar");
        assert!(
            (stack_err.rect.center().y - top_bar_0.rect.y0).abs() < 2.5,
            "stacked error bar y={} must sit at cumulative top edge y0={}",
            stack_err.rect.center().y,
            top_bar_0.rect.y0
        );
    }

    #[test]
    fn histogram_recomputes_bin_width_when_clamped_to_64_bins() {
        let c16r2_graphic = format!(
            r#"<a:graphicData uri="{CX_NS}"><c16r2:chart r:id="rIdCxHist"/></a:graphicData>"#
        );
        let hist_xml = format!(
            r#"<cx:chartSpace xmlns:cx="{CX_NS}">
  <cx:chartData><cx:data id="0">
    <cx:numDim type="val"><cx:lvl ptCount="3">
      <cx:pt idx="0">0</cx:pt><cx:pt idx="1">500</cx:pt><cx:pt idx="2">1000</cx:pt>
    </cx:lvl></cx:numDim>
  </cx:data></cx:chartData>
  <cx:chart><cx:plotArea><cx:plotAreaRegion>
    <cx:series layoutId="histogram"><cx:dataId val="0"/>
      <cx:layoutPr><cx:binning><cx:binSize>1</cx:binSize></cx:binning></cx:layoutPr>
    </cx:series>
  </cx:plotAreaRegion></cx:plotArea></cx:chart>
</cx:chartSpace>"#
        );
        let shapes = extract_shapes(&build_custom_drawing_pkg(
            &c16r2_graphic,
            "/word/charts/chartExHist.xml",
            REL_TYPE_CHART_EX,
            "charts/chartExHist.xml",
            "rIdCxHist",
            &hist_xml,
        ));
        let bars = shapes
            .iter()
            .filter(|s| {
                s.fill_color.is_some()
                    && s.fill_color != Some(RgbColor::new(255, 255, 255))
                    && s.vector_path.is_none()
            })
            .count();
        assert_eq!(bars, 64, "clamped to 64 histogram bins");
        let texts = collect_texts(&shapes);
        assert!(
            texts.iter().any(|t| t.contains("1000")),
            "bin_w must be recomputed to span [0..1000]: {texts:?}"
        );
    }

    #[test]
    fn vertical_left_and_right_axis_titles_rotate_and_clear_tick_labels() {
        let xml = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}" xmlns:a="{A_NS}">
  <c:chart><c:plotArea>
    <c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:cat><c:strLit><c:ptCount val="2"/><c:pt idx="0"><c:v>Q1</c:v></c:pt><c:pt idx="1"><c:v>Q2</c:v></c:pt></c:strLit></c:cat>
        <c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>20</c:v></c:pt></c:numLit></c:val>
      </c:ser>
      <c:axId val="1"/><c:axId val="2"/>
    </c:barChart>
    <c:lineChart>
      <c:ser><c:idx val="1"/><c:order val="1"/>
        <c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>50</c:v></c:pt><c:pt idx="1"><c:v>75</c:v></c:pt></c:numLit></c:val>
      </c:ser>
      <c:axId val="1"/><c:axId val="3"/>
    </c:lineChart>
    <c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/></c:catAx>
    <c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="l"/>
      <c:title><c:tx><c:rich><a:p><a:r><a:t>LeftYTitle</a:t></a:r></a:p></c:rich></c:tx></c:title>
    </c:valAx>
    <c:valAx><c:axId val="3"/><c:scaling/><c:axPos val="r"/>
      <c:title><c:tx><c:rich><a:p><a:r><a:t>RightYTitle</a:t></a:r></a:p></c:rich></c:tx></c:title>
    </c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
        );
        let shapes = first_drawing_shapes(Some(&xml), "rIdChart");
        let left_title = shapes
            .iter()
            .find(|s| shape_text(s) == "LeftYTitle")
            .unwrap();
        let right_title = shapes
            .iter()
            .find(|s| shape_text(s) == "RightYTitle")
            .unwrap();
        assert_eq!(
            left_title.runs[0].vertical_orientation,
            VerticalRunOrientation::RotatedCcw90
        );
        assert_eq!(
            right_title.runs[0].vertical_orientation,
            VerticalRunOrientation::RotatedCw90
        );

        let left_tick_min_x = shapes
            .iter()
            .filter(|s| matches!(shape_text(s).as_str(), "0" | "10" | "20"))
            .map(|s| s.rect.x0)
            .fold(f64::INFINITY, f64::min);
        let right_tick_max_x = shapes
            .iter()
            .filter(|s| matches!(shape_text(s).as_str(), "50" | "75"))
            .map(|s| s.rect.x1)
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(
            left_title.rect.x1 <= left_tick_min_x,
            "left title {} overlaps ticks {}",
            left_title.rect.x1,
            left_tick_min_x
        );
        assert!(
            right_title.rect.x0 >= right_tick_max_x,
            "right title {} overlaps ticks {}",
            right_title.rect.x0,
            right_tick_max_x
        );
    }

    #[test]
    fn of_pie_3d_and_percent_stacked_line_emit_data_labels() {
        let of_pie_xml = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart><c:plotArea>
    <c:ofPieChart><c:ofPieType val="pie"/><c:splitType val="pos"/><c:splitPos val="1"/>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:dLbls><c:showVal val="1"/></c:dLbls>
        <c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>80</c:v></c:pt><c:pt idx="1"><c:v>20</c:v></c:pt></c:numLit></c:val>
      </c:ser>
    </c:ofPieChart>
  </c:plotArea></c:chart>
</c:chartSpace>"#
        );
        let op_texts = collect_texts(&first_drawing_shapes(Some(&of_pie_xml), "rIdChart"));
        assert!(op_texts.iter().any(|t| t == "80") && op_texts.iter().any(|t| t == "20"));

        let pct_line_xml = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart><c:plotArea>
    <c:lineChart><c:grouping val="percentStacked"/>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:dLbls><c:showPercent val="1"/></c:dLbls>
        <c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>25</c:v></c:pt><c:pt idx="1"><c:v>50</c:v></c:pt></c:numLit></c:val>
      </c:ser>
      <c:ser><c:idx val="1"/><c:order val="1"/>
        <c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>75</c:v></c:pt><c:pt idx="1"><c:v>50</c:v></c:pt></c:numLit></c:val>
      </c:ser>
      <c:axId val="1"/><c:axId val="2"/>
    </c:lineChart>
    <c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/></c:catAx>
    <c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="l"/></c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
        );
        let line_texts = collect_texts(&first_drawing_shapes(Some(&pct_line_xml), "rIdChart"));
        assert!(
            line_texts.iter().any(|t| t == "25%"),
            "missing percentStacked line label: {line_texts:?}"
        );

        for tag in ["bar3DChart", "line3DChart", "area3DChart", "pie3DChart"] {
            let xml_3d = format!(
                r#"<c:chartSpace xmlns:c="{C_NS}">
  <c:chart><c:plotArea>
    <{tag}>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:dLbls><c:showVal val="1"/></c:dLbls>
        <c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>12</c:v></c:pt><c:pt idx="1"><c:v>34</c:v></c:pt></c:numLit></c:val>
      </c:ser>
      <c:axId val="1"/><c:axId val="2"/>
    </{tag}>
    <c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/></c:catAx>
    <c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="l"/></c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
            );
            let texts_3d = collect_texts(&first_drawing_shapes(Some(&xml_3d), "rIdChart"));
            assert!(
                texts_3d.iter().any(|t| t == "34"),
                "{tag} missing data label 34: {texts_3d:?}"
            );
        }
    }
}
