use rocx_contracts::{NodeId, PartId, ResourceLimits};

use super::{
    ChartAxisBoundsUpdate, ChartAxisTarget, ChartLegendPos, ChartPlotKind, ChartSeriesUpdate,
    read_chart_summary,
};
use crate::namespaces::{
    CHART_NS, CX_NS, DRAWINGML_NS, MC_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, RELS_NS, WML_NS, WP_NS,
};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    REL_TYPE_CHART, REL_TYPE_CHART_EX, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_PACKAGE,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::ops::{TreeDocOp, find_element_in_part};
use crate::package::OoxmlPackage;
use crate::store::{StoryScope, TransactionOptions, TreePackageStore};
use crate::tree::NodeKind;

const CHART_CT: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
const CHART_EX_CT: &str = "application/vnd.ms-office.chartex+xml";
const XLSX_CT: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

fn build_chart_test_pkg(chart_xml: &str, with_external_xlsx: bool) -> (OoxmlPackage, NodeId) {
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:c="{CHART_NS}">
  <w:body>
    <w:p>
      <w:r>
        <w:drawing>
          <wp:inline>
            <wp:extent cx="4572000" cy="3048000"/>
            <wp:docPr id="1" name="Chart 1"/>
            <a:graphic>
              <a:graphicData uri="{CHART_NS}">
                <c:chart r:id="rIdChart"/>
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
    let xlsx_ct_el = if with_external_xlsx {
        format!(r#"<Default Extension="xlsx" ContentType="{XLSX_CT}"/>"#)
    } else {
        String::new()
    };
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="{OPC_CONTENT_TYPES_NS}">
  <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
  <Default Extension="xml" ContentType="application/xml"/>
  {xlsx_ct_el}
  <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
  <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
  <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
  <Override PartName="/word/charts/chart1.xml" ContentType="{CHART_CT}"/>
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
  <Relationship Id="rIdChart" Type="{REL_TYPE_CHART}" Target="charts/chart1.xml"/>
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
        (
            "word/charts/chart1.xml".to_owned(),
            chart_xml.as_bytes().to_vec(),
        ),
    ];
    if with_external_xlsx {
        let chart_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rIdExt1" Type="{REL_TYPE_PACKAGE}" Target="../embeddings/chart1.xlsx"/>
</Relationships>"#
        );
        entries.push((
            "word/charts/_rels/chart1.xml.rels".to_owned(),
            chart_rels.into_bytes(),
        ));
        entries.push((
            "word/embeddings/chart1.xlsx".to_owned(),
            b"PK\x03\x04dummy-xlsx".to_vec(),
        ));
    }
    let refs: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let bytes = write_zip_deterministic(&refs).expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("open");
    let drawing_id = find_first_drawing_id(&pkg);
    (pkg, drawing_id)
}

fn find_first_drawing_id(pkg: &OoxmlPackage) -> NodeId {
    fn walk(el: &crate::tree::OoxmlElement) -> Option<NodeId> {
        if el.kind == NodeKind::Drawing || el.is_wml("drawing") {
            return Some(el.id);
        }
        for c in &el.children {
            if let Some(ce) = c.as_element()
                && let Some(id) = walk(ce)
            {
                return Some(id);
            }
        }
        None
    }
    walk(&pkg.main_part().root).expect("drawing id")
}

fn sample_bar_chart_xml(with_external: bool) -> String {
    let ext = if with_external {
        r#"<c:externalData r:id="rIdExt1"><c:autoUpdate val="0"/></c:externalData>"#
    } else {
        ""
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<c:chartSpace xmlns:c="{CHART_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:r="{RELS_NS}">
  <c:chart>
    <c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Initial Title</a:t></a:r></a:p></c:rich></c:tx></c:title>
    <c:plotArea>
      <c:barChart>
        <c:barDir val="col"/>
        <c:grouping val="clustered"/>
        <c:ser>
          <c:idx val="0"/><c:order val="0"/>
          <c:tx><c:strRef><c:f>Sheet1!$B$1</c:f><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>Sales</c:v></c:pt></c:strCache></c:strRef></c:tx>
          <c:cat><c:strRef><c:f>Sheet1!$A$2:$A$4</c:f><c:strCache><c:ptCount val="3"/><c:pt idx="0"><c:v>Q1</c:v></c:pt><c:pt idx="1"><c:v>Q2</c:v></c:pt><c:pt idx="2"><c:v>Q3</c:v></c:pt></c:strCache></c:strRef></c:cat>
          <c:val><c:numRef><c:f>Sheet1!$B$2:$B$4</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="3"/><c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>20</c:v></c:pt><c:pt idx="2"><c:v>30</c:v></c:pt></c:numCache></c:numRef></c:val>
        </c:ser>
        <c:axId val="1"/><c:axId val="2"/>
      </c:barChart>
      <c:catAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx>
      <c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:majorGridlines/><c:crossAx val="1"/></c:valAx>
    </c:plotArea>
    <c:legend><c:legendPos val="b"/></c:legend>
  </c:chart>
  {ext}
</c:chartSpace>"#
    )
}

#[test]
fn chart_series_update_syncs_cache_detaches_external_xlsx_and_roundtrips_undo_redo() {
    let (pkg, drawing_id) = build_chart_test_pkg(&sample_bar_chart_xml(true), true);
    let main_id = pkg.main_part_id().clone();
    let chart_id = PartId::new("word/charts/chart1.xml").unwrap();
    let xlsx_id = PartId::new("word/embeddings/chart1.xlsx").unwrap();

    let initial_sum = read_chart_summary(&pkg, &main_id, drawing_id).expect("summary");
    assert!(initial_sum.has_external_data);
    assert_eq!(initial_sum.series[0].values, vec![10.0, 20.0, 30.0]);
    assert!(pkg.raw_part(&xlsx_id).is_some());

    let mut store = TreePackageStore::new(pkg);
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::UpdateChartSeries {
                drawing_id,
                update: ChartSeriesUpdate {
                    series_index: 0,
                    name: Some("Revenue".to_owned()),
                    categories: Some(vec!["Jan".into(), "Feb".into(), "Mar".into(), "Apr".into()]),
                    values: Some(vec![12.5, 25.0, 37.5, 50.0]),
                    x_values: None,
                    bubble_sizes: None,
                },
            }],
            TransactionOptions::interactive(),
        )
        .expect("update series");

    let edited_pkg = store.package();
    edited_pkg.validate_invariants().expect("valid pkg");
    let edited_sum = read_chart_summary(edited_pkg, &main_id, drawing_id).expect("edited");
    assert!(!edited_sum.has_external_data);
    assert_eq!(edited_sum.series[0].name, "Revenue");
    assert_eq!(
        edited_sum.series[0].categories,
        vec!["Jan", "Feb", "Mar", "Apr"]
    );
    assert_eq!(edited_sum.series[0].values, vec![12.5, 25.0, 37.5, 50.0]);
    assert!(edited_pkg.raw_part(&xlsx_id).is_none());
    assert!(
        edited_pkg
            .relationships()
            .find_by_id(Some(&chart_id), "rIdExt1")
            .is_none()
    );
    let chart_rels_id = PartId::new("word/charts/_rels/chart1.xml.rels").unwrap();
    assert!(edited_pkg.part(&chart_rels_id).is_none());

    // Undo restores externalData, .rels entry, .xlsx raw part, and old series cache.
    store.undo().expect("undo");
    let undone_pkg = store.package();
    undone_pkg.validate_invariants().expect("valid undone");
    let undone_sum = read_chart_summary(undone_pkg, &main_id, drawing_id).expect("undone");
    assert!(undone_sum.has_external_data);
    assert_eq!(undone_sum.series[0].name, "Sales");
    assert_eq!(undone_sum.series[0].values, vec![10.0, 20.0, 30.0]);
    assert!(undone_pkg.raw_part(&xlsx_id).is_some());
    assert!(
        undone_pkg
            .relationships()
            .find_by_id(Some(&chart_id), "rIdExt1")
            .is_some()
    );
    assert!(undone_pkg.part(&chart_rels_id).is_some());

    // Redo reapplies cleanly.
    store.redo().expect("redo");
    let redone_pkg = store.package();
    let redone_sum = read_chart_summary(redone_pkg, &main_id, drawing_id).expect("redone");
    assert!(!redone_sum.has_external_data);
    assert_eq!(redone_sum.series[0].values, vec![12.5, 25.0, 37.5, 50.0]);
}

#[test]
fn chart_title_legend_type_and_axis_ops_mutate_and_serialize_cleanly() {
    let (pkg, drawing_id) = build_chart_test_pkg(&sample_bar_chart_xml(false), false);
    let main_id = pkg.main_part_id().clone();
    let mut store = TreePackageStore::new(pkg);

    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::SetChartTitle {
                    drawing_id,
                    title: Some("Updated Chart Title".to_owned()),
                },
                TreeDocOp::SetChartLegend {
                    drawing_id,
                    visible: true,
                    pos: Some(ChartLegendPos::Right),
                },
                TreeDocOp::SetChartAxisBounds {
                    drawing_id,
                    update: ChartAxisBoundsUpdate {
                        target: ChartAxisTarget::PrimaryValue,
                        min: Some(Some(1.0)),
                        max: Some(Some(1000.0)),
                        reversed: Some(true),
                        log_base: Some(Some(10.0)),
                        title: Some(Some("Log Units".to_owned())),
                    },
                },
                TreeDocOp::SetChartType {
                    drawing_id,
                    kind: ChartPlotKind::Scatter,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("multi chart edits");

    let s = read_chart_summary(store.package(), &main_id, drawing_id).expect("summary");
    assert_eq!(s.title.as_deref(), Some("Updated Chart Title"));
    assert!(s.legend_visible);
    assert_eq!(s.legend_pos, Some(ChartLegendPos::Right));
    assert_eq!(s.plot_kind, Some(ChartPlotKind::Scatter));
    assert_eq!(s.series[0].x_values, vec![1.0, 2.0, 3.0]);
    assert_eq!(s.series[0].values, vec![10.0, 20.0, 30.0]);
    let val_ax = s
        .axes
        .iter()
        .find(|a| a.kind == "valAx" && a.ax_id == 2)
        .expect("valAx");
    assert_eq!(val_ax.min, Some(1.0));
    assert_eq!(val_ax.max, Some(1000.0));
    assert!(val_ax.reversed);
    assert_eq!(val_ax.log_base, Some(10.0));
    assert_eq!(val_ax.title.as_deref(), Some("Log Units"));

    // Convert to doughnut (drops axes) then back to bar (re-synthesizes axes), then clear title/legend.
    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::SetChartType {
                    drawing_id,
                    kind: ChartPlotKind::Doughnut,
                },
                TreeDocOp::SetChartType {
                    drawing_id,
                    kind: ChartPlotKind::Bar,
                },
                TreeDocOp::SetChartTitle {
                    drawing_id,
                    title: None,
                },
                TreeDocOp::SetChartLegend {
                    drawing_id,
                    visible: false,
                    pos: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("convert & clear");

    let saved = store.package().to_bytes().expect("save");
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    let rid = find_first_drawing_id(&reopened);
    let rs = read_chart_summary(&reopened, reopened.main_part_id(), rid).expect("reopened");
    assert_eq!(rs.plot_kind, Some(ChartPlotKind::Bar));
    assert_eq!(rs.title, None);
    assert!(!rs.legend_visible);
    assert_eq!(rs.axes.len(), 2);
}

#[test]
fn chart_ops_reject_invalid_inputs_and_chart_ex() {
    let (pkg, drawing_id) = build_chart_test_pkg(&sample_bar_chart_xml(false), false);
    let mut store = TreePackageStore::new(pkg);

    assert!(
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::UpdateChartSeries {
                    drawing_id,
                    update: ChartSeriesUpdate {
                        series_index: 99,
                        name: None,
                        categories: None,
                        values: Some(vec![1.0]),
                        x_values: None,
                        bubble_sizes: None,
                    },
                }],
                TransactionOptions::interactive(),
            )
            .is_err()
    );

    assert!(
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::UpdateChartSeries {
                    drawing_id,
                    update: ChartSeriesUpdate {
                        series_index: 0,
                        name: None,
                        categories: None,
                        values: Some(vec![f64::NAN]),
                        x_values: None,
                        bubble_sizes: None,
                    },
                }],
                TransactionOptions::interactive(),
            )
            .is_err()
    );

    assert!(
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetChartAxisBounds {
                    drawing_id,
                    update: ChartAxisBoundsUpdate {
                        target: ChartAxisTarget::PrimaryValue,
                        min: Some(Some(50.0)),
                        max: Some(Some(10.0)),
                        reversed: None,
                        log_base: None,
                        title: None,
                    },
                }],
                TransactionOptions::interactive(),
            )
            .is_err()
    );

    assert!(
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetChartAxisBounds {
                    drawing_id,
                    update: ChartAxisBoundsUpdate {
                        target: ChartAxisTarget::PrimaryValue,
                        min: None,
                        max: None,
                        reversed: None,
                        log_base: Some(Some(1.0)),
                        title: None,
                    },
                }],
                TransactionOptions::interactive(),
            )
            .is_err()
    );

    // ChartEx package with mc:AlternateContent Requires="cx1" inspects cleanly & rejects edits.
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:mc="{MC_NS}" xmlns:cx="{CX_NS}" xmlns:cx1="http://schemas.microsoft.com/office/drawing/2015/9/8/chartex">
  <w:body>
    <w:p><w:r>
      <mc:AlternateContent>
        <mc:Choice Requires="cx1">
          <w:drawing><wp:inline><wp:extent cx="4572000" cy="3048000"/><wp:docPr id="1" name="Ex"/><a:graphic><a:graphicData uri="{CX_NS}"><cx:chart r:id="rIdEx"/></a:graphicData></a:graphic></wp:inline></w:drawing>
        </mc:Choice>
        <mc:Fallback><w:t>Fallback</w:t></mc:Fallback>
      </mc:AlternateContent>
    </w:r></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let chart_ex_xml = format!(
        r#"<cx:chartSpace xmlns:cx="{CX_NS}" xmlns:a="{DRAWINGML_NS}"><cx:chartData><cx:data id="0"/></cx:chartData><cx:chart><cx:title><cx:tx><cx:txData><cx:v>Waterfall</cx:v></cx:txData></cx:tx></cx:title><cx:plotArea><cx:plotAreaRegion/></cx:plotArea></cx:chart></cx:chartSpace>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/charts/chartEx1.xml" ContentType="{CHART_EX_CT}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdEx" Type="{REL_TYPE_CHART_EX}" Target="charts/chartEx1.xml"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".into(), ct.as_bytes()),
        ("_rels/.rels".into(), root_rels.as_bytes()),
        ("word/_rels/document.xml.rels".into(), doc_rels.as_bytes()),
        ("word/document.xml".into(), doc_xml.as_bytes()),
        ("word/styles.xml".into(), styles_xml.as_bytes()),
        ("word/settings.xml".into(), settings_xml.as_bytes()),
        ("word/charts/chartEx1.xml".into(), chart_ex_xml.as_bytes()),
    ])
    .unwrap();
    let (ex_pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let ex_did = find_first_drawing_id(&ex_pkg);
    let ex_sum = read_chart_summary(&ex_pkg, ex_pkg.main_part_id(), ex_did).expect("ex summary");
    assert!(ex_sum.is_chart_ex);
    assert_eq!(ex_sum.title.as_deref(), Some("Waterfall"));

    let _ = find_element_in_part;
    let mut ex_store = TreePackageStore::new(ex_pkg);
    assert!(
        ex_store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetChartTitle {
                    drawing_id: ex_did,
                    title: Some("Nope".to_owned()),
                }],
                TransactionOptions::interactive(),
            )
            .is_err()
    );
}

#[test]
fn set_chart_type_preserves_combo_axes_and_fixes_horz_bar_to_scatter_and_xy_bounds() {
    let chart_xml = format!(
        r#"<c:chartSpace xmlns:c="{CHART_NS}" xmlns:a="{DRAWINGML_NS}">
  <c:chart>
    <c:plotArea>
      <c:barChart>
        <c:barDir val="bar"/><c:grouping val="clustered"/>
        <c:ser><c:idx val="0"/><c:order val="0"/>
          <c:tx><c:v>Horz</c:v></c:tx>
          <c:cat><c:strLit><c:ptCount val="2"/><c:pt idx="0"><c:v>A</c:v></c:pt><c:pt idx="1"><c:v>B</c:v></c:pt></c:strLit></c:cat>
          <c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>20</c:v></c:pt></c:numLit></c:val>
        </c:ser>
        <c:axId val="1"/><c:axId val="2"/>
      </c:barChart>
      <c:lineChart>
        <c:ser><c:idx val="1"/><c:order val="1"/>
          <c:tx><c:v>SecLine</c:v></c:tx>
          <c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>5</c:v></c:pt><c:pt idx="1"><c:v>15</c:v></c:pt></c:numLit></c:val>
        </c:ser>
        <c:axId val="1"/><c:axId val="3"/>
      </c:lineChart>
      <c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="l"/></c:catAx>
      <c:valAx><c:axId val="2"/><c:scaling><c:min val="0"/><c:max val="50"/></c:scaling><c:axPos val="b"/></c:valAx>
      <c:valAx><c:axId val="3"/><c:scaling><c:min val="0"/><c:max val="30"/></c:scaling><c:axPos val="r"/></c:valAx>
    </c:plotArea>
  </c:chart>
</c:chartSpace>"#
    );
    let (pkg, _) = build_chart_test_pkg(&chart_xml, false);
    let did = find_first_drawing_id(&pkg);
    let mut store = TreePackageStore::new(pkg);

    // Converting first plot (BarHorz) in combo to Pie must keep shared axId=1 and secondary axId=3 untouched!
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetChartType {
                drawing_id: did,
                kind: ChartPlotKind::Pie,
            }],
            TransactionOptions::interactive(),
        )
        .expect("combo horz -> pie");
    let pie_sum = read_chart_summary(store.package(), store.package().main_part_id(), did).unwrap();
    assert_eq!(pie_sum.plot_kind, Some(ChartPlotKind::Pie));
    assert!(pie_sum.axes.iter().any(|a| a.ax_id == 1));
    assert!(
        pie_sum
            .axes
            .iter()
            .any(|a| a.ax_id == 3 && a.pos.as_deref() == Some("r"))
    );
    assert!(!pie_sum.axes.iter().any(|a| a.ax_id == 2));

    store.undo().expect("undo to bar horz");

    // Single-plot BarHorz -> Scatter converts catAx("l") -> valAx("b") and valAx("b") -> valAx("l")
    let single_horz = format!(
        r#"<c:chartSpace xmlns:c="{CHART_NS}" xmlns:a="{DRAWINGML_NS}">
  <c:chart><c:plotArea>
    <c:barChart><c:barDir val="bar"/>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:cat><c:strLit><c:ptCount val="2"/><c:pt idx="0"><c:v>1</c:v></c:pt><c:pt idx="1"><c:v>2</c:v></c:pt></c:strLit></c:cat>
        <c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>20</c:v></c:pt></c:numLit></c:val>
      </c:ser>
      <c:axId val="10"/><c:axId val="20"/>
    </c:barChart>
    <c:catAx><c:axId val="10"/><c:scaling/><c:axPos val="l"/></c:catAx>
    <c:valAx><c:axId val="20"/><c:scaling><c:min val="5"/><c:max val="25"/></c:scaling><c:axPos val="b"/></c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
    );
    let (pkg2, _) = build_chart_test_pkg(&single_horz, false);
    let did2 = find_first_drawing_id(&pkg2);
    let mut s2 = TreePackageStore::new(pkg2);
    s2.transact_story(
        StoryScope::Body,
        [TreeDocOp::SetChartType {
            drawing_id: did2,
            kind: ChartPlotKind::Scatter,
        }],
        TransactionOptions::interactive(),
    )
    .expect("horz -> scatter");
    let sc_sum = read_chart_summary(s2.package(), s2.package().main_part_id(), did2).unwrap();
    assert_eq!(sc_sum.plot_kind, Some(ChartPlotKind::Scatter));
    let ax10 = sc_sum.axes.iter().find(|a| a.ax_id == 10).unwrap();
    let ax20 = sc_sum.axes.iter().find(|a| a.ax_id == 20).unwrap();
    assert_eq!(ax10.kind, "valAx");
    assert_eq!(ax10.pos.as_deref(), Some("b"));
    assert_eq!(ax20.kind, "valAx");
    assert_eq!(ax20.pos.as_deref(), Some("l"));
    assert_eq!(ax20.min, Some(5.0));

    // PrimaryValue targets Y axis (20, "l") and PrimaryCategory targets X axis (10, "b") on Scatter.
    s2.transact_story(
        StoryScope::Body,
        [
            TreeDocOp::SetChartAxisBounds {
                drawing_id: did2,
                update: ChartAxisBoundsUpdate {
                    target: ChartAxisTarget::PrimaryValue,
                    min: Some(Some(0.0)),
                    max: Some(Some(100.0)),
                    reversed: None,
                    log_base: None,
                    title: None,
                },
            },
            TreeDocOp::SetChartAxisBounds {
                drawing_id: did2,
                update: ChartAxisBoundsUpdate {
                    target: ChartAxisTarget::PrimaryCategory,
                    min: Some(Some(1.0)),
                    max: Some(Some(10.0)),
                    reversed: None,
                    log_base: None,
                    title: None,
                },
            },
        ],
        TransactionOptions::interactive(),
    )
    .expect("xy scatter axis targeting");
    let sc_after = read_chart_summary(s2.package(), s2.package().main_part_id(), did2).unwrap();
    assert_eq!(
        sc_after.axes.iter().find(|a| a.ax_id == 20).unwrap().max,
        Some(100.0)
    );
    assert_eq!(
        sc_after.axes.iter().find(|a| a.ax_id == 10).unwrap().min,
        Some(1.0)
    );
}

#[test]
fn scatter_to_bubble_and_col_preserves_xy_axis_ids_bounds_and_titles() {
    let scatter_xml = format!(
        r#"<c:chartSpace xmlns:c="{CHART_NS}" xmlns:a="{DRAWINGML_NS}">
  <c:chart><c:plotArea>
    <c:scatterChart>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:xVal><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>1</c:v></c:pt><c:pt idx="1"><c:v>5</c:v></c:pt></c:numLit></c:xVal>
        <c:yVal><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>50</c:v></c:pt></c:numLit></c:yVal>
      </c:ser>
      <c:axId val="11"/><c:axId val="22"/>
    </c:scatterChart>
    <c:valAx><c:axId val="11"/><c:scaling><c:min val="0"/><c:max val="10"/></c:scaling><c:axPos val="b"/>
      <c:title><c:tx><c:rich><a:p><a:r><a:t>XAxis</a:t></a:r></a:p></c:rich></c:tx></c:title>
    </c:valAx>
    <c:valAx><c:axId val="22"/><c:scaling><c:min val="0"/><c:max val="100"/></c:scaling><c:axPos val="l"/>
      <c:title><c:tx><c:rich><a:p><a:r><a:t>YAxis</a:t></a:r></a:p></c:rich></c:tx></c:title>
    </c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
    );
    let (pkg, did) = build_chart_test_pkg(&scatter_xml, false);
    let mut store = TreePackageStore::new(pkg);

    // Scatter -> Bubble keeps X(11, "b") & Y(22, "l") with bounds & titles intact.
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetChartType {
                drawing_id: did,
                kind: ChartPlotKind::Bubble,
            }],
            TransactionOptions::interactive(),
        )
        .expect("scatter -> bubble");
    let bub = read_chart_summary(store.package(), store.package().main_part_id(), did).unwrap();
    assert_eq!(bub.plot_kind, Some(ChartPlotKind::Bubble));
    let bx = bub.axes.iter().find(|a| a.ax_id == 11).unwrap();
    let by = bub.axes.iter().find(|a| a.ax_id == 22).unwrap();
    assert_eq!(bx.kind, "valAx");
    assert_eq!(bx.pos.as_deref(), Some("b"));
    assert_eq!(bx.max, Some(10.0));
    assert_eq!(bx.title.as_deref(), Some("XAxis"));
    assert_eq!(by.kind, "valAx");
    assert_eq!(by.pos.as_deref(), Some("l"));
    assert_eq!(by.max, Some(100.0));
    assert_eq!(by.title.as_deref(), Some("YAxis"));

    // Bubble -> Col keeps X(11, "b") as catAx & Y(22, "l") as valAx without swapping!
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetChartType {
                drawing_id: did,
                kind: ChartPlotKind::Col,
            }],
            TransactionOptions::interactive(),
        )
        .expect("bubble -> col");
    let col = read_chart_summary(store.package(), store.package().main_part_id(), did).unwrap();
    assert_eq!(col.plot_kind, Some(ChartPlotKind::Col));
    let cx = col.axes.iter().find(|a| a.ax_id == 11).unwrap();
    let cy = col.axes.iter().find(|a| a.ax_id == 22).unwrap();
    assert_eq!(cx.kind, "catAx");
    assert_eq!(cx.pos.as_deref(), Some("b"));
    assert_eq!(cx.title.as_deref(), Some("XAxis"));
    assert_eq!(cy.kind, "valAx");
    assert_eq!(cy.pos.as_deref(), Some("l"));
    assert_eq!(cy.max, Some(100.0));
    assert_eq!(cy.title.as_deref(), Some("YAxis"));
}
