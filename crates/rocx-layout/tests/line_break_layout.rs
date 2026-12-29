//! Comprehensive Task 5 integration tests: proofing intervals, paragraph border grouping,
//! line spacing rules, pagination keeps/widows, document properties & field settlement,
//! SDT/legacy form controls, and compatibility-gated manual break stretching.

use std::sync::Arc;

use rocx_contracts::{
    HyphenationAcrossPageRule, HyphenationSettings, ParagraphComposerMode, ResourceLimits,
    WordSpacingControl,
};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{
    BlockBox, BorderEdgeKind, CaretPosition, FieldDateTime, FormattingMarkKind, HitTargetKind,
    HitTestScope, InlineSpacerKind, LayoutOptions, ParagraphBox, PositionedRunKind, ShadingKind,
    UnderlineStyle, caret_at, hit_test, layout_document_full, selection_rects,
};
use rocx_proof::ProofEngine;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, LifecycleOp, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
    REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES,
    TransactionOptions, TreePackageStore, WML_NS, write_zip_deterministic,
};

const W14_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
const CP_NS: &str = "http://schemas.openxmlformats.org/package/2006/metadata/core-properties";
const CUSTOM_PROPS_NS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/custom-properties";
const VT_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes";
const REL_CORE_PROPS: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties";
const REL_CUSTOM_PROPS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties";

fn build_pkg(
    doc_xml: &str,
    styles_xml: &str,
    settings_xml: &str,
    core_xml: Option<&str>,
    custom_xml: Option<&str>,
) -> OoxmlPackage {
    let mut ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    let mut root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );

    let mut extra: Vec<(String, Vec<u8>)> = Vec::new();
    if let Some(core) = core_xml {
        ct.push_str(
            r#"<Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>"#,
        );
        root_rels.push_str(&format!(
            r#"<Relationship Id="rId2" Type="{REL_CORE_PROPS}" Target="docProps/core.xml"/>"#
        ));
        extra.push(("docProps/core.xml".to_owned(), core.as_bytes().to_vec()));
    }
    if let Some(custom) = custom_xml {
        ct.push_str(
            r#"<Override PartName="/docProps/custom.xml" ContentType="application/vnd.openxmlformats-officedocument.custom-properties+xml"/>"#,
        );
        root_rels.push_str(&format!(
            r#"<Relationship Id="rId3" Type="{REL_CUSTOM_PROPS}" Target="docProps/custom.xml"/>"#
        ));
        extra.push(("docProps/custom.xml".to_owned(), custom.as_bytes().to_vec()));
    }
    ct.push_str("</Types>");
    root_rels.push_str("</Relationships>");

    let mut entries: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), ct.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes().to_vec()),
        (
            "word/settings.xml".to_owned(),
            settings_xml.as_bytes().to_vec(),
        ),
    ];
    entries.extend(extra);
    let borrowed: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

fn bundled_measurer() -> ShapedTextMeasurer {
    ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)))
}

fn page_paragraphs(doc: &rocx_layout::DocumentLayout, page_idx: usize) -> Vec<&ParagraphBox> {
    let mut out = Vec::new();
    for col in doc.pages[page_idx].columns.iter() {
        for blk in col.blocks.iter() {
            if let BlockBox::Paragraph(p) = blk {
                out.push(p.as_ref());
            }
        }
    }
    out
}

#[test]
fn proofing_squiggles_map_misspelled_words_over_vanish_and_no_proof() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:r><w:t xml:space="preserve">Hello </w:t></w:r>
                <w:r><w:rPr><w:vanish/></w:rPr><w:t>xyz</w:t></w:r>
                <w:r><w:t xml:space="preserve">zzqqww </w:t></w:r>
                <w:r><w:rPr><w:noProof/></w:rPr><w:t>mmnnoo</w:t></w:r>
            </w:p>
        </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let mut proof = ProofEngine::new();

    let layout = layout_document_full(&pkg, &measurer, Some(&mut proof), &LayoutOptions::default())
        .expect("layout with proofing");
    let p = page_paragraphs(&layout, 0)[0];
    assert_eq!(p.proof_spans.len(), 1);
    assert_eq!(p.proof_spans[0].utf16_start, 9);
    assert_eq!(p.proof_spans[0].utf16_end, 15);
    assert_eq!(p.proof_squiggles.len(), 1);
    assert_eq!(p.lines[0].proof_squiggles.len(), 1);

    let sq = &p.lines[0].proof_squiggles[0];
    let hello_run = &p.lines[0].runs[0];
    assert!(sq.x_pt >= hello_run.x_pt + hello_run.width_pt - 1e-4);
    assert!(sq.width_pt > 10.0);
}

#[test]
fn paragraph_borders_group_adjacent_matching_edges_and_emit_between() {
    let p_bdr = r#"<w:pBdr>
        <w:top w:val="single" w:sz="8" w:space="4" w:color="1F4E79"/>
        <w:left w:val="single" w:sz="8" w:space="4" w:color="1F4E79"/>
        <w:bottom w:val="single" w:sz="8" w:space="4" w:color="1F4E79"/>
        <w:right w:val="single" w:sz="8" w:space="4" w:color="1F4E79"/>
        <w:between w:val="single" w:sz="4" w:space="2" w:color="4472C4"/>
    </w:pBdr><w:shd w:val="clear" w:fill="E8F1FA"/>"#;
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr>{p_bdr}</w:pPr><w:r><w:t>First</w:t></w:r></w:p>
            <w:p><w:pPr>{p_bdr}</w:pPr><w:r><w:t>Middle</w:t></w:r></w:p>
            <w:p><w:pPr>{p_bdr}</w:pPr><w:r><w:t>Last</w:t></w:r></w:p>
        </w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();

    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("bordered layout");
    let ps = page_paragraphs(&layout, 0);
    assert_eq!(ps.len(), 3);

    let has_edge =
        |p: &ParagraphBox, edge: BorderEdgeKind| p.borders.iter().any(|b| b.edge == edge);
    assert!(has_edge(ps[0], BorderEdgeKind::Top));
    assert!(!has_edge(ps[0], BorderEdgeKind::Between));
    assert!(!has_edge(ps[0], BorderEdgeKind::Bottom));
    assert!(has_edge(ps[0], BorderEdgeKind::Left));
    assert!(has_edge(ps[0], BorderEdgeKind::Right));
    assert!(ps[0].rect.y0 < ps[0].content_rect.y0);
    assert_eq!(ps[0].shadings.len(), 1);
    assert_eq!(ps[0].shadings[0].kind, ShadingKind::Paragraph);

    assert!(!has_edge(ps[1], BorderEdgeKind::Top));
    assert!(has_edge(ps[1], BorderEdgeKind::Between));
    assert!(!has_edge(ps[1], BorderEdgeKind::Bottom));

    assert!(!has_edge(ps[2], BorderEdgeKind::Top));
    assert!(has_edge(ps[2], BorderEdgeKind::Between));
    assert!(has_edge(ps[2], BorderEdgeKind::Bottom));
}

#[test]
fn line_spacing_rules_widow_control_and_keep_next_paginate_correctly() {
    // 144pt height, 18pt top+bottom margins -> 108pt usable height per page.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:spacing w:line="400" w:lineRule="exact"/></w:pPr><w:r><w:t>Exact20</w:t></w:r></w:p>
            <w:p><w:pPr><w:spacing w:line="600" w:lineRule="atLeast"/></w:pPr><w:r><w:t>AtLeast30</w:t></w:r></w:p>
            <w:p><w:pPr><w:spacing w:line="480" w:lineRule="auto"/></w:pPr><w:r><w:t>DoubleAuto</w:t></w:r></w:p>
            <w:p><w:pPr><w:keepNext/><w:spacing w:line="400" w:lineRule="exact"/></w:pPr><w:r><w:t>KeepHeading</w:t></w:r></w:p>
            <w:p><w:pPr><w:spacing w:line="800" w:lineRule="exact"/></w:pPr><w:r><w:t>TallFollower</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="2880"/><w:pgMar w:top="360" w:bottom="360" w:left="720" w:right="720"/></w:sectPr>
        </w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("keepNext pagination");

    assert_eq!(layout.pages.len(), 2);
    let p0 = page_paragraphs(&layout, 0);
    let p1 = page_paragraphs(&layout, 1);
    assert_eq!(p0.len(), 3);
    assert!((p0[0].lines[0].rect.height() - 20.0).abs() < 1e-4);
    assert!((p0[1].lines[0].rect.height() - 30.0).abs() < 1e-4);
    assert!(p0[2].lines[0].rect.height() >= 22.0);
    // KeepHeading moved together with TallFollower onto Page 2.
    assert_eq!(p1.len(), 2);
    assert!(p1[0].keep_next);
}

#[test]
fn fields_evaluate_doc_properties_seq_ref_pageref_styleref_and_cycle_guard() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
                <w:bookmarkStart w:id="1" w:name="secIntro"/>
                <w:r><w:t>Intro Heading</w:t></w:r>
                <w:bookmarkEnd w:id="1"/>
            </w:p>
            <w:p>
                <w:fldSimple w:instr="TITLE"/>
                <w:r><w:t>|</w:t></w:r>
                <w:fldSimple w:instr="AUTHOR"/>
                <w:r><w:t>|</w:t></w:r>
                <w:fldSimple w:instr='DOCPROPERTY "ProjectCode"'/>
                <w:r><w:t>|</w:t></w:r>
                <w:fldSimple w:instr="FILENAME"/>
                <w:r><w:t>|</w:t></w:r>
                <w:fldSimple w:instr='DATE \@ "yyyy-MM-dd"'/>
                <w:r><w:t>|</w:t></w:r>
                <w:fldSimple w:instr="SEQ Figure"/>
                <w:r><w:t>|</w:t></w:r>
                <w:fldSimple w:instr="SEQ Figure"/>
            </w:p>
            <w:p><w:r><w:br w:type="page"/></w:r></w:p>
            <w:p>
                <w:fldSimple w:instr="REF secIntro"/>
                <w:r><w:t>|</w:t></w:r>
                <w:fldSimple w:instr="PAGEREF secIntro"/>
                <w:r><w:t>|</w:t></w:r>
                <w:fldSimple w:instr="STYLEREF Heading1"/>
                <w:r><w:t>|</w:t></w:r>
                <w:fldSimple w:instr="DDE Excel Sheet1"><w:r><w:t>SafeCached</w:t></w:r></w:fldSimple>
            </w:p>
            <w:p>
                <w:bookmarkStart w:id="2" w:name="cycA"/>
                <w:fldSimple w:instr="REF cycB"><w:r><w:t>A</w:t></w:r></w:fldSimple>
                <w:bookmarkEnd w:id="2"/>
            </w:p>
            <w:p>
                <w:bookmarkStart w:id="3" w:name="cycB"/>
                <w:fldSimple w:instr="REF cycA"><w:r><w:t>B</w:t></w:r></w:fldSimple>
                <w:bookmarkEnd w:id="3"/>
            </w:p>
        </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style>
            <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
        </w:styles>"#
    );
    let core_xml = format!(
        r#"<cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}"><dc:title>Spec Title</dc:title><dc:creator>Ada</dc:creator></cp:coreProperties>"#
    );
    let custom_xml = format!(
        r#"<Properties xmlns="{CUSTOM_PROPS_NS}" xmlns:vt="{VT_NS}"><property fmtid="{{D5CDD505-2E9C-101B-9397-08002B2CF9AE}}" pid="2" name="ProjectCode"><vt:lpwstr>PRJ-42</vt:lpwstr></property></Properties>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings, Some(&core_xml), Some(&custom_xml));
    let measurer = bundled_measurer();

    let opts = LayoutOptions {
        document_filename: Some("report.docx"),
        reference_datetime: Some(FieldDateTime {
            year: 2026,
            month: 11,
            day: 20,
            hour: 9,
            minute: 30,
            second: 0,
        }),
        ..LayoutOptions::default()
    };
    let layout = layout_document_full(&pkg, &measurer, None, &opts).expect("fields settlement");
    assert_eq!(layout.pages.len(), 2);
    assert!(layout.bookmarks.contains_key("secIntro"));

    let p0 = page_paragraphs(&layout, 0);
    let field_runs_p0: Vec<_> = p0[1].lines[0]
        .runs
        .iter()
        .filter(|r| r.kind == PositionedRunKind::FieldResult)
        .collect();
    // TITLE("Spec Title"), AUTHOR("Ada"), DOCPROPERTY("PRJ-42"), FILENAME("report.docx"), DATE("2026-11-20"), SEQ 1("1"), SEQ 2("2")
    assert_eq!(field_runs_p0.len(), 7);
    assert_eq!(field_runs_p0[0].glyphs.len(), "Spec Title".len());
    assert_eq!(field_runs_p0[1].glyphs.len(), "Ada".len());
    assert_eq!(field_runs_p0[2].glyphs.len(), "PRJ-42".len());
    assert_eq!(field_runs_p0[3].glyphs.len(), "report.docx".len());
    assert_eq!(field_runs_p0[4].glyphs.len(), "2026-11-20".len());
    assert_ne!(
        field_runs_p0[5].glyphs[0].glyph_id,
        field_runs_p0[6].glyphs[0].glyph_id
    );

    let p1 = page_paragraphs(&layout, 1);
    let ref_para = p1
        .iter()
        .find(|p| {
            p.lines.first().is_some_and(|l| {
                l.runs
                    .iter()
                    .any(|r| r.kind == PositionedRunKind::FieldResult)
            })
        })
        .expect("page 2 field para");
    let f_runs: Vec<_> = ref_para.lines[0]
        .runs
        .iter()
        .filter(|r| r.kind == PositionedRunKind::FieldResult)
        .collect();
    assert_eq!(f_runs.len(), 3);
    assert_eq!(f_runs[0].glyphs.len(), "Intro Heading".len());
    assert_eq!(f_runs[1].glyphs.len(), 1); // page "1"
    assert_eq!(f_runs[2].glyphs.len(), "Intro Heading".len());
}

#[test]
fn sdt_controls_and_legacy_checkboxes_plus_unstretched_manual_breaks() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}"><w:body>
            <w:p>
                <w:sdt>
                    <w:sdtPr>
                        <w:alias w:val="AcceptTerms"/>
                        <w14:checkbox><w14:checked w14:val="1"/></w14:checkbox>
                    </w:sdtPr>
                    <w:sdtContent><w:r><w:t>☐</w:t></w:r></w:sdtContent>
                </w:sdt>
                <w:r>
                    <w:fldChar w:fldCharType="begin">
                        <w:ffData><w:name w:val="LegacyAck"/><w:checkBox><w:checked w:val="1"/></w:checkBox></w:ffData>
                    </w:fldChar>
                </w:r>
                <w:r><w:instrText xml:space="preserve"> FORMCHECKBOX </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p>
            <w:p>
                <w:pPr><w:jc w:val="both"/></w:pPr>
                <w:r><w:t>Short one</w:t><w:br/><w:t>Trailing line</w:t></w:r>
            </w:p>
        </w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("sdt + break layout");
    let ps = page_paragraphs(&layout, 0);
    assert_eq!(ps.len(), 2);

    assert_eq!(ps[0].sdt_controls.len(), 2);
    assert_eq!(ps[0].sdt_controls[0].checked, Some(true));
    assert_eq!(ps[0].sdt_controls[1].checked, Some(true));
    assert!(
        ps[0].lines[0]
            .runs
            .iter()
            .any(|r| r.kind == PositionedRunKind::SdtControl)
    );

    // Under legacy compatibility mode, manual `<w:br/>` inside `jc=both` stretches to fill column.
    let manual_line_legacy = &ps[1].lines[0];
    assert!(manual_line_legacy.ended_by_manual_break);
    assert!(manual_line_legacy.rect.width() > 400.0);

    // With `<w:doNotExpandShiftReturn/>` (`UnstretchedManualBreakLines`), `<w:br/>` stays narrow.
    let settings_unstretched = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:doNotExpandShiftReturn/></w:compat></w:settings>"#
    );
    let pkg_unstretched = build_pkg(&doc, &styles, &settings_unstretched, None, None);
    let layout_unstretched =
        layout_document_full(&pkg_unstretched, &measurer, None, &LayoutOptions::default())
            .expect("unstretched break layout");
    let ps_unstretched = page_paragraphs(&layout_unstretched, 0);
    let manual_line_unstretched = &ps_unstretched[1].lines[0];
    assert!(manual_line_unstretched.ended_by_manual_break);
    assert!(manual_line_unstretched.rect.width() < 200.0);
}

#[test]
fn compat_underline_trailing_spaces_and_preserve_exact_baseline_toggle() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t xml:space="preserve">Word   </w:t></w:r>
            </w:p>
            <w:p>
                <w:pPr><w:spacing w:line="480" w:lineRule="exact"/></w:pPr>
                <w:r><w:rPr><w:sz w:val="22"/></w:rPr><w:t>Exact line</w:t></w:r>
            </w:p>
        </w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let measurer = bundled_measurer();

    let settings_default = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg_def = build_pkg(&doc, &styles, &settings_default, None, None);
    let lay_def =
        layout_document_full(&pkg_def, &measurer, None, &LayoutOptions::default()).expect("def");
    let ps_def = page_paragraphs(&lay_def, 0);
    assert_eq!(ps_def[0].lines[0].runs.len(), 2);
    assert_eq!(ps_def[0].lines[0].runs[0].underline, UnderlineStyle::Single);
    assert_eq!(ps_def[0].lines[0].runs[1].underline, UnderlineStyle::None);
    assert!(((ps_def[1].lines[0].baseline_y_pt - ps_def[1].lines[0].rect.y0) - 19.2).abs() < 0.05);

    let settings_compat = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:ulTrailSpace/><w:noExtraLineSpacing/></w:compat></w:settings>"#
    );
    let pkg_compat = build_pkg(&doc, &styles, &settings_compat, None, None);
    let lay_compat = layout_document_full(&pkg_compat, &measurer, None, &LayoutOptions::default())
        .expect("compat");
    let ps_compat = page_paragraphs(&lay_compat, 0);
    assert!(
        ps_compat[0].lines[0]
            .runs
            .iter()
            .all(|r| r.underline == UnderlineStyle::Single)
    );
    let line_compat = &ps_compat[1].lines[0];
    assert!((line_compat.rect.height() - 24.0).abs() < 0.05);
    let compat_baseline_rel = line_compat.baseline_y_pt - line_compat.rect.y0;
    assert!(
        (compat_baseline_rel - line_compat.ascent_pt.min(24.0)).abs() < 0.05,
        "expected preserved face ascent baseline {}, got {compat_baseline_rel}",
        line_compat.ascent_pt.min(24.0),
    );
    assert!(compat_baseline_rel < 15.0);
}

#[test]
fn field_result_utf16_clamping_and_proofing_after_dynamic_fields() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:t xml:space="preserve"> hello </w:t></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> DATE </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>?</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:t xml:space="preserve"> hte</w:t></w:r>
            </w:p>
        </w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let mut engine = ProofEngine::default();
    let layout = layout_document_full(
        &pkg,
        &measurer,
        Some(&mut engine),
        &LayoutOptions {
            reference_datetime: Some(FieldDateTime {
                year: 2026,
                month: 11,
                day: 20,
                hour: 10,
                minute: 0,
                second: 0,
            }),
            ..LayoutOptions::default()
        },
    )
    .expect("field + proof layout");

    let p = page_paragraphs(&layout, 0)[0];
    let runs = &p.lines[0].runs;
    let field_runs: Vec<_> = runs
        .iter()
        .filter(|r| r.kind == PositionedRunKind::FieldResult)
        .collect();
    assert_eq!(field_runs.len(), 2);
    // Empty complex PAGE field has cursor offset 0 and source len 0 (never overlaps [0..7)).
    assert_eq!(field_runs[0].utf16_start, 0);
    assert_eq!(field_runs[0].utf16_len, 0);
    assert!(
        field_runs[0]
            .glyphs
            .iter()
            .all(|g| g.cluster_utf16 == 0 && g.utf16_len == 0)
    );
    // Cached "?" DATE field has source range [7..8) even though "2026-11-20" is 10 chars.
    assert_eq!(field_runs[1].utf16_start, 7);
    assert_eq!(field_runs[1].utf16_len, 1);
    assert!(field_runs[1].glyphs.iter().all(
        |g| g.cluster_utf16 >= 7 && g.cluster_utf16.saturating_add(u32::from(g.utf16_len)) <= 8
    ));

    let text_runs: Vec<_> = runs
        .iter()
        .filter(|r| r.kind == PositionedRunKind::Text)
        .collect();
    assert_eq!(text_runs.len(), 2);
    assert_eq!(text_runs[0].utf16_start, 0);
    assert_eq!(text_runs[0].utf16_len, 7);
    assert_eq!(text_runs[1].utf16_start, 8);
    assert_eq!(text_runs[1].utf16_len, 4);

    assert_eq!(p.proof_squiggles.len(), 1);
    let sq = &p.proof_squiggles[0];
    assert!(
        sq.x_pt >= field_runs[1].x_pt + field_runs[1].width_pt,
        "squiggle x {} overlapped field run ending at {}",
        sq.x_pt,
        field_runs[1].x_pt + field_runs[1].width_pt
    );
    assert!(sq.x_pt + sq.width_pt <= text_runs[1].x_pt + text_runs[1].width_pt + 0.5);
}

#[test]
fn cjk_cross_script_and_cross_run_autospace_and_balanced_spaces() {
    let measurer = bundled_measurer();
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let make_doc = |auto_de: bool| {
        let de_attr = if auto_de { "1" } else { "0" };
        format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:autoSpaceDE w:val="{de_attr}"/></w:pPr>
                    <w:r><w:rPr><w:rFonts w:ascii="Calibri" w:eastAsia="SimSun"/></w:rPr><w:t>中文abc</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:autoSpaceDE w:val="{de_attr}"/></w:pPr>
                    <w:r><w:t xml:space="preserve">hello </w:t></w:r>
                    <w:r><w:rPr><w:rFonts w:eastAsia="SimSun"/></w:rPr><w:t>中文</w:t></w:r>
                </w:p>
            </w:body></w:document>"#
        )
    };
    let settings_plain = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let settings_bal = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:balanceSingleByteDoubleByteWidth/></w:compat></w:settings>"#
    );

    let lay_on = layout_document_full(
        &build_pkg(&make_doc(true), &styles, &settings_plain, None, None),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("cjk on");
    let lay_off = layout_document_full(
        &build_pkg(&make_doc(false), &styles, &settings_plain, None, None),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("cjk off");
    let lay_bal = layout_document_full(
        &build_pkg(&make_doc(true), &styles, &settings_bal, None, None),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("cjk balanced");

    let w_on = page_paragraphs(&lay_on, 0)[0].lines[0].rect.width();
    let w_off = page_paragraphs(&lay_off, 0)[0].lines[0].rect.width();
    assert!(
        w_on > w_off + 1.5,
        "expected cross-script autoSpaceDE gap in 中文abc: on={w_on}, off={w_off}"
    );

    let hello_plain_w = page_paragraphs(&lay_on, 0)[1].lines[0].runs[0].width_pt;
    let hello_bal_w = page_paragraphs(&lay_bal, 0)[1].lines[0].runs[0].width_pt;
    assert!(
        (hello_bal_w - hello_plain_w).abs() > 0.5,
        "expected paragraph CJK context to adjust single-byte space in 'hello ': plain={hello_plain_w}, bal={hello_bal_w}"
    );
}

#[test]
fn justified_both_expands_word_spaces_and_shifts_inline_decorations() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><w:body>
            <w:p>
                <w:pPr><w:jc w:val="both"/></w:pPr>
                <w:r><w:t xml:space="preserve">alpha beta </w:t></w:r>
                <w:r><w:rPr><w:highlight w:val="yellow"/></w:rPr><w:t>gamma</w:t></w:r>
                <w:r><w:drawing><wp:inline><wp:extent cx="254000" cy="127000"/><wp:docPr id="1" name="img"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"/></a:graphic></wp:inline></w:drawing></w:r>
                <w:r><w:t xml:space="preserve"> superlongunbreakablewordtoforcewrap_abcdefghijklmnopqrstuvwxyz_0123456789_extra_letters_here_now</w:t></w:r>
            </w:p>
            <w:p>
                <w:pPr><w:jc w:val="left"/></w:pPr>
                <w:r><w:t xml:space="preserve">alpha beta gamma</w:t></w:r>
            </w:p>
        </w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("justified layout");
    let ps = page_paragraphs(&layout, 0);
    assert!(ps[0].lines.len() >= 2);
    let line0 = &ps[0].lines[0];
    let ref_run = &ps[1].lines[0].runs[0];

    let gamma_run = line0
        .runs
        .iter()
        .find(|r| r.glyphs.len() == 5 && r.utf16_start == 11)
        .expect("gamma run on line 0");
    assert!(
        (gamma_run.glyphs[0].advance_pt - ref_run.glyphs[11].advance_pt).abs() < 0.05,
        "expected intra-word glyph advances unchanged under jc=both"
    );
    let alpha_run = &line0.runs[0];
    let space_adv = alpha_run.glyphs[5].advance_pt;
    assert!(
        space_adv > ref_run.glyphs[5].advance_pt + 20.0,
        "expected word space to expand under jc=both: {space_adv}"
    );
    let hl_box = line0
        .shadings
        .iter()
        .find(|s| s.kind == ShadingKind::Highlight)
        .expect("highlight shading shifted with gamma");
    assert!((hl_box.rect.x0 - gamma_run.x_pt).abs() < 0.5);
    assert!(((hl_box.rect.x1 - hl_box.rect.x0) - gamma_run.width_pt).abs() < 0.5);
    let img_spacer = line0
        .spacers
        .iter()
        .find(|s| matches!(s.kind, InlineSpacerKind::InlineDrawing(_)))
        .expect("inline drawing spacer on line 0");
    assert!((img_spacer.x_pt - (gamma_run.x_pt + gamma_run.width_pt)).abs() < 0.5);
}

#[test]
fn styleref_case_fold_section_breaks_widows_keeps_midpage_and_borders() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter One</w:t></w:r></w:p>
            <w:p>
                <w:pPr><w:sectPr/></w:pPr>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> STYLEREF "Heading 1" </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>old</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p>
            <w:p>
                <w:pPr><w:sectPr><w:type w:val="nextPage"/></w:sectPr></w:pPr>
                <w:r><w:t>Before break</w:t><w:br w:type="page"/><w:t>After break</w:t></w:r>
            </w:p>
            <w:p>
                <w:pPr>
                    <w:sectPr><w:type w:val="continuous"/></w:sectPr>
                    <w:pBdr>
                        <w:top w:val="single" w:sz="8" w:space="2" w:color="111111"/>
                        <w:bottom w:val="single" w:sz="8" w:space="2" w:color="111111"/>
                        <w:between w:val="single" w:sz="8" w:space="2" w:color="111111"/>
                    </w:pBdr>
                </w:pPr>
                <w:r><w:t>Bordered before page break</w:t></w:r>
            </w:p>
            <w:p>
                <w:pPr>
                    <w:sectPr><w:type w:val="nextPage"/></w:sectPr>
                    <w:pageBreakBefore/>
                    <w:pBdr>
                        <w:top w:val="single" w:sz="8" w:space="2" w:color="111111"/>
                        <w:bottom w:val="single" w:sz="8" w:space="2" w:color="111111"/>
                        <w:between w:val="single" w:sz="8" w:space="2" w:color="111111"/>
                    </w:pBdr>
                </w:pPr>
                <w:r><w:t>Bordered after page break</w:t></w:r>
            </w:p>
            <w:p><w:r><w:t>On even page section</w:t></w:r></w:p>
            <w:sectPr><w:type w:val="evenPage"/></w:sectPr>
        </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:styleId="Heading1">
                <w:name w:val="heading 1"/>
            </w:style>
        </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("sec/brk");

    // STYLEREF "Heading 1" resolves Chapter One (len 11) against styleId="Heading1".
    let p0_1 = page_paragraphs(&layout, 0)[1];
    let styref_run = p0_1.lines[0]
        .runs
        .iter()
        .find(|r| r.kind == PositionedRunKind::FieldResult)
        .expect("styleref field run");
    assert_eq!(styref_run.glyphs.len(), 11);

    // Mid-paragraph `<w:br w:type="page"/>` puts Before break on Page 1 (num 2) and After break on Page 2 (num 3).
    assert_eq!(layout.pages[1].display_page_number, 2);
    let p1 = page_paragraphs(&layout, 1)[0];
    assert_eq!(p1.lines.len(), 1);
    assert!(p1.lines[0].ended_by_page_break);
    assert_eq!(layout.pages[2].display_page_number, 3);
    let p2_first = page_paragraphs(&layout, 2)[0];
    assert_eq!(p2_first.lines.len(), 1);
    assert!(!p2_first.lines[0].ended_by_page_break);

    // Continuous section on Page 2 stays on display_page_number 3 and retains `Bottom` border before `nextPage`.
    let bordered_before = page_paragraphs(&layout, 2)[1];
    assert!(
        bordered_before
            .borders
            .iter()
            .any(|b| b.edge == BorderEdgeKind::Bottom)
    );
    assert_eq!(layout.pages[3].display_page_number, 4);
    let bordered_after = page_paragraphs(&layout, 3)[0];
    assert!(
        bordered_after
            .borders
            .iter()
            .any(|b| b.edge == BorderEdgeKind::Top)
    );
    assert!(
        !bordered_after
            .borders
            .iter()
            .any(|b| b.edge == BorderEdgeKind::Between)
    );

    // Incoming `evenPage` from even page 4 inserts blank filler (page 5) and places content on page 6.
    assert!(layout.pages[4].is_blank_filler);
    assert_eq!(layout.pages[4].display_page_number, 5);
    assert_eq!(layout.pages[5].display_page_number, 6);

    // Also test 3-line widowControl move-whole, keepNext + next_gap overflow, and list marker wrap.
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/></Relationships>"#
    );
    let num_xml = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
            <w:abstractNum w:abstractNumId="1">
                <w:lvl w:ilvl="0">
                    <w:start w:val="1"/>
                    <w:numFmt w:val="decimal"/>
                    <w:lvlText w:val="%1."/>
                    <w:suff w:val="tab"/>
                    <w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr>
                </w:lvl>
            </w:abstractNum>
            <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
        </w:numbering>"#
    );
    let narrow_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr><w:spacing w:line="240" w:lineRule="exact"/></w:pPr>
                <w:r><w:t>aaaaaaaa bbbbbbbb cccccccc</w:t></w:r>
            </w:p>
            <w:p><w:pPr><w:spacing w:line="960" w:lineRule="exact"/></w:pPr><w:r><w:t>Spacer</w:t></w:r></w:p>
            <w:p>
                <w:pPr>
                    <w:widowControl/><w:spacing w:line="240" w:lineRule="exact"/>
                    <w:sectPr><w:pgSz w:w="2880" w:h="2000"/><w:pgMar w:top="0" w:right="0" w:bottom="0" w:left="0"/></w:sectPr>
                </w:pPr>
                <w:r><w:t>L1</w:t><w:br/><w:t>L2</w:t><w:br/><w:t>L3</w:t></w:r>
            </w:p>
            <w:p><w:pPr><w:spacing w:line="1400" w:lineRule="exact"/></w:pPr><w:r><w:t>Top filler</w:t></w:r></w:p>
            <w:p><w:pPr><w:keepNext/><w:spacing w:line="240" w:lineRule="exact"/></w:pPr><w:r><w:t>Heading fit alone</w:t></w:r></w:p>
            <w:p><w:pPr><w:spacing w:before="500" w:line="240" w:lineRule="exact"/></w:pPr><w:r><w:t>Kept child</w:t></w:r></w:p>
            <w:sectPr><w:type w:val="nextPage"/><w:pgSz w:w="2880" w:h="2000"/><w:pgMar w:top="0" w:right="0" w:bottom="0" w:left="0"/></w:sectPr>
        </w:body></w:document>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), narrow_doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/numbering.xml".to_owned(), num_xml.as_bytes()),
    ])
    .expect("zip narrow");
    let (pkg_narrow, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
    let lay_narrow = layout_document_full(&pkg_narrow, &measurer, None, &LayoutOptions::default())
        .expect("narrow");
    // List marker paragraph width <= col_width (144pt).
    let list_para = page_paragraphs(&lay_narrow, 0)[0];
    assert!(list_para.lines.len() >= 2);
    assert!(
        list_para.lines[0].rect.x1 <= 144.5,
        "list line 0 overflowed column width 144pt: x1={}",
        list_para.lines[0].rect.x1
    );
    // 3-line widowControl moved whole to page 1 (so only list_para + Spacer fit on page 0).
    let p0_narrow = page_paragraphs(&lay_narrow, 0);
    assert_eq!(p0_narrow.len(), 2);
    let moved_widow = page_paragraphs(&lay_narrow, 1)[0];
    assert_eq!(moved_widow.lines.len(), 3);
    // keepNext overflow due to next_gap pushes both onto the final page together.
    let last_sec_p_idx = lay_narrow.pages.len() - 1;
    let last_paras = page_paragraphs(&lay_narrow, last_sec_p_idx);
    assert_eq!(last_paras.len(), 2);
}

fn assert_contiguous_justified_line(line: &rocx_layout::LineBox, min_right_x: f64) {
    let visible_runs: Vec<_> = line
        .runs
        .iter()
        .filter(|r| r.kind != PositionedRunKind::Hidden && !r.glyphs.is_empty())
        .collect();
    assert!(!visible_runs.is_empty());
    let last_run = visible_runs.last().expect("last run");
    assert!(
        last_run.x_pt + last_run.width_pt > min_right_x,
        "line ended at {} <= {min_right_x}",
        last_run.x_pt + last_run.width_pt
    );

    for (r_idx, run) in visible_runs.iter().enumerate() {
        let first_g = run.glyphs.first().expect("first glyph");
        let last_g = run.glyphs.last().expect("last glyph");
        assert!(
            (f64::from(first_g.x_pt) - run.x_pt).abs() < 0.01,
            "run {r_idx} x_pt {} diverged from first glyph x {}",
            run.x_pt,
            first_g.x_pt
        );
        let glyphs_end = f64::from(last_g.x_pt) + f64::from(last_g.advance_pt);
        assert!(
            (glyphs_end - (run.x_pt + run.width_pt)).abs() < 0.01,
            "run {r_idx} right {} diverged from last glyph right {glyphs_end}",
            run.x_pt + run.width_pt
        );
        for pair in run.glyphs.windows(2) {
            let expected = f64::from(pair[0].x_pt) + f64::from(pair[0].advance_pt);
            let actual = f64::from(pair[1].x_pt);
            assert!(
                (expected - actual).abs() < 0.01,
                "detached intra-run glyph in run {r_idx}: expected {expected}, actual {actual}"
            );
        }
        if r_idx + 1 < visible_runs.len() {
            let next_run = visible_runs[r_idx + 1];
            let run_end = run.x_pt + run.width_pt;
            assert!(
                (run_end - next_run.x_pt).abs() < 0.01,
                "detached run seam {r_idx}->{} ({run_end} vs {})",
                r_idx + 1,
                next_run.x_pt
            );
        }
    }
}

#[test]
fn justified_both_and_distribute_multi_run_past_300pt_keep_contiguous_glyphs() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:pPr><w:jc w:val="both"/></w:pPr>
                <w:r><w:t xml:space="preserve">alpha01 bravo02 charlie03 delta04 echo05 </w:t></w:r>
                <w:r><w:rPr><w:highlight w:val="yellow"/></w:rPr><w:t xml:space="preserve">foxtrot06 golf07 hotel08 </w:t></w:r>
                <w:r><w:t xml:space="preserve">india09 juliet10 superlongwrapwordtopushlineoneover_padding_xyz_123456</w:t></w:r>
            </w:p>
            <w:p>
                <w:pPr><w:jc w:val="distribute"/></w:pPr>
                <w:r><w:t>distAlphaOneTwoThreeFourFiveSixSevenEightNineTen</w:t></w:r>
                <w:r><w:rPr><w:highlight w:val="cyan"/></w:rPr><w:t>distBravoElevenTwelve</w:t></w:r>
            </w:p>
        </w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("justified >300pt");

    let ps = page_paragraphs(&layout, 0);
    assert!(ps[0].lines.len() >= 2);
    let both_line0 = &ps[0].lines[0];
    assert_contiguous_justified_line(both_line0, 535.0);
    let both_hl = both_line0
        .shadings
        .iter()
        .find(|s| s.kind == ShadingKind::Highlight)
        .expect("both highlight");
    let both_mid_run = &both_line0.runs[1];
    assert!((both_hl.rect.x0 - both_mid_run.x_pt).abs() < 0.05);
    assert!((both_hl.rect.x1 - (both_mid_run.x_pt + both_mid_run.width_pt)).abs() < 0.05);

    assert_eq!(ps[1].lines.len(), 1);
    let dist_line = &ps[1].lines[0];
    assert_contiguous_justified_line(dist_line, 535.0);
    let dist_hl = dist_line
        .shadings
        .iter()
        .find(|s| s.kind == ShadingKind::Highlight)
        .expect("dist highlight");
    let dist_second_run = &dist_line.runs[1];
    assert!((dist_hl.rect.x0 - dist_second_run.x_pt).abs() < 0.05);
    assert!((dist_hl.rect.x1 - (dist_second_run.x_pt + dist_second_run.width_pt)).abs() < 0.05);
}

#[test]
fn decimal_tab_aligns_on_clamped_dynamic_field_result() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:pPr><w:tabs><w:tab w:val="decimal" w:pos="4320"/></w:tabs></w:pPr>
                <w:r><w:t>Amt</w:t><w:tab/></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> DOCPROPERTY Amount </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p>
            <w:p>
                <w:pPr><w:tabs><w:tab w:val="decimal" w:pos="4320"/></w:tabs></w:pPr>
                <w:r><w:t>Sub</w:t><w:tab/></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> DOCPROPERTY ShortAmt </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>1</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p>
        </w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let custom_xml = format!(
        r#"<Properties xmlns="{CUSTOM_PROPS_NS}" xmlns:vt="{VT_NS}">
            <property fmtid="{{D5CDD505-2E9C-101B-9397-08002B2CF9AE}}" pid="2" name="Amount"><vt:lpwstr>1234.56</vt:lpwstr></property>
            <property fmtid="{{D5CDD505-2E9C-101B-9397-08002B2CF9AE}}" pid="3" name="ShortAmt"><vt:lpwstr>98765.43</vt:lpwstr></property>
        </Properties>"#
    );
    let pkg = build_pkg(&doc, &styles, &settings, None, Some(&custom_xml));
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("decimal tab clamped fields");

    let stop_x_pt = layout.pages[0].columns[0].rect.x0 + 216.0;
    let ps = page_paragraphs(&layout, 0);

    let amt_field = ps[0].lines[0]
        .runs
        .iter()
        .find(|r| r.kind == PositionedRunKind::FieldResult)
        .expect("Amount field run");
    assert_eq!(amt_field.utf16_start, 4);
    assert_eq!(amt_field.utf16_len, 0);
    assert_eq!(amt_field.glyphs.len(), 7);
    let amt_dot_x = f64::from(amt_field.glyphs[4].x_pt);
    assert!(
        (amt_dot_x - stop_x_pt).abs() < 0.5,
        "Amount decimal dot at {amt_dot_x} != stop {stop_x_pt}"
    );
    assert!(amt_field.x_pt + amt_field.width_pt > stop_x_pt + 5.0);

    let sub_field = ps[1].lines[0]
        .runs
        .iter()
        .find(|r| r.kind == PositionedRunKind::FieldResult)
        .expect("ShortAmt field run");
    assert_eq!(sub_field.utf16_start, 4);
    assert_eq!(sub_field.utf16_len, 1);
    assert_eq!(sub_field.glyphs.len(), 8);
    let sub_dot_x = f64::from(sub_field.glyphs[5].x_pt);
    assert!(
        (sub_dot_x - stop_x_pt).abs() < 0.5,
        "ShortAmt decimal dot at {sub_dot_x} != stop {stop_x_pt}"
    );
    assert!(sub_field.x_pt + sub_field.width_pt > stop_x_pt + 5.0);
}

#[test]
fn drop_cap_dropped_in_margin_rtl_short_para_and_d12_incremental_parity() {
    use rocx_contracts::DropCapMode;
    use rocx_layout::{
        CompatibilityProfile, IncrementalLayoutCache, StyleCascade, ThemeCatalog,
        layout_document_incremental,
    };
    use rocx_store::{StoryScope, TransactionOptions, TreeDocOp, TreePackageStore};

    let measurer = bundled_measurer();
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);

    // 1. Dropped (3 lines, 144 twips = 7.2pt gap) with long body paragraph (>= 4 lines)
    //    and a second case with a 1-line short body paragraph followed by a trailing block.
    let long_body = "orem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat. Duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore eu fugiat nulla pariatur.";
    let doc_dropped = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:framePr w:dropCap="drop" w:lines="3" w:hSpace="144" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/></w:pPr><w:r><w:t>L</w:t></w:r></w:p>
            <w:p><w:r><w:t>{long_body}</w:t></w:r></w:p>
            <w:p><w:r><w:t>Following paragraph</w:t></w:r></w:p>
        </w:body></w:document>"#
    );
    let pkg_drop = build_pkg(&doc_dropped, &styles, &settings, None, None);

    // Verify ResolvedParagraphStyle::drop_cap parsed cleanly.
    let cascade = StyleCascade::from_package(
        &pkg_drop,
        &ThemeCatalog::from_package(&pkg_drop),
        &CompatibilityProfile::from_package(&pkg_drop),
    );
    let first_p = pkg_drop.main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap();
    let first_p_pr = first_p
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("pPr"));
    let resolved = cascade.resolve_paragraph(None, first_p_pr.map(|v| &**v), None);
    let dc = resolved
        .drop_cap
        .as_ref()
        .expect("ResolvedParagraphStyle::drop_cap must parse framePr");
    assert_eq!(dc.mode, DropCapMode::Dropped);
    assert_eq!(dc.lines, 3);
    assert!((dc.distance_pt - 7.2).abs() < 1e-6);

    let lay_drop = layout_document_full(&pkg_drop, &measurer, None, &LayoutOptions::default())
        .expect("dropped layout");
    let col_rect = lay_drop.pages[0].columns[0].rect;
    let ps_drop = page_paragraphs(&lay_drop, 0);
    assert_eq!(ps_drop.len(), 3);
    let drop_box = ps_drop[0];
    let body_box = ps_drop[1];
    assert!(
        (drop_box.content_rect.x0 - col_rect.x0).abs() < 0.5,
        "LTR dropped cap must sit at col_x0 ({}), got {}",
        col_rect.x0,
        drop_box.content_rect.x0
    );
    assert!(
        drop_box.lines[0].runs[0].font_size_pt > 20.0,
        "3-line drop cap font must be scaled up (>20pt), got {}",
        drop_box.lines[0].runs[0].font_size_pt
    );
    assert!(
        body_box.lines.len() >= 4,
        "long body paragraph should wrap to >=4 lines, got {}",
        body_box.lines.len()
    );
    let drop_x1 = drop_box.content_rect.x1;
    for l_idx in 0..3 {
        let line_x0 = body_box.lines[l_idx].runs[0].x_pt;
        assert!(
            line_x0 >= drop_x1 + 7.2 - 0.5,
            "body line {l_idx} x0={line_x0} must clear drop cap x1+hSpace={}",
            drop_x1 + 7.2
        );
    }
    let line3_x0 = body_box.lines[3].runs[0].x_pt;
    assert!(
        line3_x0 < drop_x1,
        "body line 3 x0={line3_x0} below drop cap must expand back to column start {}",
        col_rect.x0
    );

    // 2. Short 1-line body paragraph beside 3-line Dropped AND InMargin drop cap pushes next block >= drop_y1.
    let doc_short = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:framePr w:dropCap="drop" w:lines="3" w:hSpace="144" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/></w:pPr><w:r><w:t>S</w:t></w:r></w:p>
            <w:p><w:r><w:t>hort one line.</w:t></w:r></w:p>
            <w:p><w:r><w:t>After short</w:t></w:r></w:p>
        </w:body></w:document>"#
    );
    let pkg_short = build_pkg(&doc_short, &styles, &settings, None, None);
    let lay_short = layout_document_full(&pkg_short, &measurer, None, &LayoutOptions::default())
        .expect("short body layout");
    let ps_short = page_paragraphs(&lay_short, 0);
    assert!(
        ps_short[2].rect.y0 >= ps_short[0].content_rect.y1 - 0.05,
        "subsequent block y0={} must be >= drop_y1={}",
        ps_short[2].rect.y0,
        ps_short[0].content_rect.y1
    );

    // 3. InMargin LTR: drop cap placed in left margin without narrowing body lines, and clears short body.
    let doc_margin = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:framePr w:dropCap="margin" w:lines="3" w:hSpace="144" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/></w:pPr><w:r><w:t>M</w:t></w:r></w:p>
            <w:p><w:r><w:t>argin short line.</w:t></w:r></w:p>
            <w:p><w:r><w:t>Below margin drop cap</w:t></w:r></w:p>
        </w:body></w:document>"#
    );
    let pkg_margin = build_pkg(&doc_margin, &styles, &settings, None, None);
    let lay_margin = layout_document_full(&pkg_margin, &measurer, None, &LayoutOptions::default())
        .expect("in-margin layout");
    let col_m = lay_margin.pages[0].columns[0].rect;
    let ps_m = page_paragraphs(&lay_margin, 0);
    assert!(
        ps_m[0].content_rect.x1 <= col_m.x0 - 7.2 + 0.5,
        "LTR InMargin drop cap x1={} must sit in left margin <= {}",
        ps_m[0].content_rect.x1,
        col_m.x0 - 7.2
    );
    assert!(
        (ps_m[1].lines[0].runs[0].x_pt - col_m.x0).abs() < 0.5,
        "InMargin must not narrow body lines: x_pt={}, col_x0={}",
        ps_m[1].lines[0].runs[0].x_pt,
        col_m.x0
    );
    assert!(
        ps_m[2].rect.y0 >= ps_m[0].content_rect.y1 - 0.05,
        "InMargin short body must push next block below drop_y1"
    );

    // 4. RTL Dropped and RTL InMargin anchor on the right edge / right margin.
    let doc_rtl = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:framePr w:dropCap="drop" w:lines="3" w:hSpace="144" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/><w:bidi/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>ا</w:t></w:r></w:p>
            <w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>لحديث طويل جداً عن التصميم الطباعي العربي المتقن في المستندات</w:t></w:r></w:p>
            <w:p><w:pPr><w:framePr w:dropCap="margin" w:lines="2" w:hSpace="144" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/><w:bidi/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>ب</w:t></w:r></w:p>
            <w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>سم الله</w:t></w:r></w:p>
        </w:body></w:document>"#
    );
    let pkg_rtl = build_pkg(&doc_rtl, &styles, &settings, None, None);
    let lay_rtl = layout_document_full(&pkg_rtl, &measurer, None, &LayoutOptions::default())
        .expect("rtl drop cap layout");
    let col_r = lay_rtl.pages[0].columns[0].rect;
    let ps_r = page_paragraphs(&lay_rtl, 0);
    assert!(
        (ps_r[0].content_rect.x1 - col_r.x1).abs() < 0.5,
        "RTL Dropped cap x1={} must anchor at col_x1={}",
        ps_r[0].content_rect.x1,
        col_r.x1
    );
    let rtl_body_run = &ps_r[1].lines[0].runs[0];
    assert!(
        rtl_body_run.x_pt + rtl_body_run.width_pt <= ps_r[0].content_rect.x0 - 7.2 + 0.5,
        "RTL body line right edge must clear RTL drop cap x0 - hSpace"
    );
    assert!(
        ps_r[2].content_rect.x0 >= col_r.x1 + 7.2 - 0.5,
        "RTL InMargin drop cap x0={} must sit in right margin >= {}",
        ps_r[2].content_rect.x0,
        col_r.x1 + 7.2
    );

    // 5. Standalone drop cap (no following body paragraph) advances cursor cleanly without panic.
    let doc_standalone = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:framePr w:dropCap="drop" w:lines="3" w:hSpace="144" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/></w:pPr><w:r><w:t>Z</w:t></w:r></w:p>
        </w:body></w:document>"#
    );
    let pkg_standalone = build_pkg(&doc_standalone, &styles, &settings, None, None);
    let lay_standalone =
        layout_document_full(&pkg_standalone, &measurer, None, &LayoutOptions::default())
            .expect("standalone drop cap layout");
    assert_eq!(page_paragraphs(&lay_standalone, 0).len(), 1);

    // 6. D12 incremental layout parity after editing body paragraph beside drop cap.
    let mut store = TreePackageStore::new(pkg_short);
    let mut cache = IncrementalLayoutCache::new();
    let opts = LayoutOptions::default();
    let _initial =
        layout_document_incremental(store.package(), &measurer, None, &opts, &mut cache, None)
            .expect("initial inc");
    let body_id = store.body().index().paragraphs()[1];
    let chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_id,
                offset: 0,
                text: "Extra prefix ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit body para");
    let inc = layout_document_incremental(
        store.package(),
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&chg),
    )
    .expect("inc after body edit");
    let full = layout_document_full(store.package(), &measurer, None, &opts).expect("full");
    assert_eq!(
        inc.layout_hash(),
        full.layout_hash(),
        "D12 incremental layout_hash must equal full after editing body paragraph beside drop cap"
    );

    // 7. D12 incremental layout parity after editing the drop-cap frame paragraph itself.
    let frame_id = store.body().index().paragraphs()[0];
    let frame_chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: frame_id,
                offset: 1,
                text: "h".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit drop cap frame para");
    let inc_frame = layout_document_incremental(
        store.package(),
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&frame_chg),
    )
    .expect("inc after frame edit");
    let full_frame =
        layout_document_full(store.package(), &measurer, None, &opts).expect("full after frame");
    assert_eq!(
        inc_frame.layout_hash(),
        full_frame.layout_hash(),
        "D12 incremental layout_hash must equal full after editing drop-cap frame paragraph"
    );
}

#[test]
fn multi_line_composer_reduces_justification_variance_falls_back_safely_and_matches_d12() {
    use rocx_contracts::ParagraphComposerMode;
    use rocx_layout::composer::{MAX_COMPOSER_ITEMS, MAX_COMPOSER_LOOKAHEAD};
    use rocx_layout::{CompatibilityProfile, IncrementalLayoutCache, layout_document_incremental};
    use rocx_store::{ROCX_EXT_NS, StoryScope, TransactionOptions, TreeDocOp, TreePackageStore};

    assert_eq!(MAX_COMPOSER_ITEMS, 4_096);
    assert_eq!(MAX_COMPOSER_LOOKAHEAD, 64);

    let measurer = bundled_measurer();
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Carlito"/><w:sz w:val="22"/></w:rPr>
            </w:style>
        </w:styles>"#
    );

    // Narrow 144pt text column (pgSz=4320 twips = 216pt, left/right margins = 720 twips = 36pt each).
    // Greedy puts "alpha beta gamma" on line 1, leaving only "one two" before a long word on line 2.
    let uneven_text =
        "alpha beta gamma one two supercalifragilisticexpialidocious trailing words here";
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:pPr><w:jc w:val="both"/></w:pPr>
                <w:r><w:t>{uneven_text}</w:t></w:r>
            </w:p>
            <w:sectPr>
                <w:pgSz w:w="4320" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="720" w:bottom="1440" w:left="720"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let settings_greedy = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let settings_multi = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="rocxParagraphComposer" w:uri="{ROCX_EXT_NS}" w:val="multiLine"/></w:compat></w:settings>"#
    );

    let pkg_greedy = build_pkg(&doc_xml, &styles_xml, &settings_greedy, None, None);
    let pkg_multi = build_pkg(&doc_xml, &styles_xml, &settings_multi, None, None);
    assert_eq!(
        CompatibilityProfile::from_package(&pkg_greedy).paragraph_composer(),
        ParagraphComposerMode::Greedy
    );
    assert_eq!(
        CompatibilityProfile::from_package(&pkg_multi).paragraph_composer(),
        ParagraphComposerMode::MultiLine
    );

    let greedy_layout =
        layout_document_full(&pkg_greedy, &measurer, None, &LayoutOptions::default())
            .expect("greedy layout");
    let greedy_layout_repeat =
        layout_document_full(&pkg_greedy, &measurer, None, &LayoutOptions::default())
            .expect("greedy repeat");
    assert_eq!(
        greedy_layout.layout_hash(),
        greedy_layout_repeat.layout_hash()
    );

    let multi_opts = LayoutOptions {
        paragraph_composer: Some(ParagraphComposerMode::MultiLine),
        ..LayoutOptions::default()
    };
    let multi_via_opts =
        layout_document_full(&pkg_greedy, &measurer, None, &multi_opts).expect("multi via opts");
    let multi_via_compat =
        layout_document_full(&pkg_multi, &measurer, None, &LayoutOptions::default())
            .expect("multi via compat");
    assert_eq!(
        multi_via_opts.layout_hash(),
        multi_via_compat.layout_hash(),
        "LayoutOptions::paragraph_composer and compatSetting must produce identical hash"
    );
    assert_ne!(multi_via_compat.layout_hash(), greedy_layout.layout_hash());

    // Measure max space stretch across non-final lines.
    let max_space_adv = |layout: &rocx_layout::DocumentLayout| -> f64 {
        let p = page_paragraphs(layout, 0)[0];
        let mut max_adv = 0.0_f64;
        for line in p.lines.iter() {
            if line.is_last_line_of_paragraph {
                continue;
            }
            for mark in line.formatting_marks.iter() {
                if mark.kind == FormattingMarkKind::Space {
                    max_adv = max_adv.max(mark.advance_pt);
                }
            }
        }
        max_adv
    };
    let greedy_max_space = max_space_adv(&greedy_layout);
    let multi_max_space = max_space_adv(&multi_via_compat);
    assert!(
        multi_max_space < greedy_max_space - 1.0,
        "MultiLine composer must reduce severe space stretch (greedy={greedy_max_space:.2}, multi={multi_max_space:.2})"
    );

    // Determinism across fresh BundledOnly font registry.
    let measurer2 = bundled_measurer();
    let multi_repeat =
        layout_document_full(&pkg_multi, &measurer2, None, &LayoutOptions::default())
            .expect("multi repeat");
    assert_eq!(multi_via_compat.layout_hash(), multi_repeat.layout_hash());

    // Fallback 1: tabbed paragraph produces identical page geometry to Greedy.
    let tabbed_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:pPr><w:jc w:val="both"/></w:pPr>
                <w:r><w:t>First</w:t><w:tab/><w:t>second column text wrapping across multiple lines</w:t></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="4320" w:h="15840"/></w:sectPr>
        </w:body></w:document>"#
    );
    let pkg_tab_g = build_pkg(&tabbed_doc, &styles_xml, &settings_greedy, None, None);
    let pkg_tab_m = build_pkg(&tabbed_doc, &styles_xml, &settings_multi, None, None);
    let tab_g =
        layout_document_full(&pkg_tab_g, &measurer, None, &LayoutOptions::default()).unwrap();
    let tab_m =
        layout_document_full(&pkg_tab_m, &measurer, None, &LayoutOptions::default()).unwrap();
    assert_eq!(tab_g.pages[0].content_hash(), tab_m.pages[0].content_hash());

    // Fallback 2: oversized (> MAX_COMPOSER_ITEMS) paragraph produces identical page geometry to Greedy.
    let huge_text = vec!["word"; MAX_COMPOSER_ITEMS + 64].join(" ");
    let huge_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:t>{huge_text}</w:t></w:r></w:p>
            <w:sectPr/>
        </w:body></w:document>"#
    );
    let pkg_huge_g = build_pkg(&huge_doc, &styles_xml, &settings_greedy, None, None);
    let pkg_huge_m = build_pkg(&huge_doc, &styles_xml, &settings_multi, None, None);
    let huge_g =
        layout_document_full(&pkg_huge_g, &measurer, None, &LayoutOptions::default()).unwrap();
    let huge_m =
        layout_document_full(&pkg_huge_m, &measurer, None, &LayoutOptions::default()).unwrap();
    assert_eq!(huge_g.pages.len(), huge_m.pages.len());
    for (pg, pm) in huge_g.pages.iter().zip(huge_m.pages.iter()) {
        assert_eq!(pg.content_hash(), pm.content_hash());
    }

    // D12 full-vs-incremental parity under MultiLine composer across paragraph edit.
    let mut store = TreePackageStore::new(pkg_multi);
    let mut cache = IncrementalLayoutCache::new();
    let _init = layout_document_incremental(
        store.package(),
        &measurer,
        None,
        &LayoutOptions::default(),
        &mut cache,
        None,
    )
    .expect("init inc");
    let pid = store.body().index().paragraphs()[0];
    let chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: pid,
                offset: 0,
                text: "Lead ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit para");
    let inc = layout_document_incremental(
        store.package(),
        &measurer,
        None,
        &LayoutOptions::default(),
        &mut cache,
        Some(&chg),
    )
    .expect("inc after edit");
    let full = layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
        .expect("full after edit");
    assert_eq!(
        inc.layout_hash(),
        full.layout_hash(),
        "D12 incremental layout_hash must equal full under MultiLine composer"
    );
}

#[test]
fn sdt_controls_resolve_all_seven_kinds_table_cells_and_d12_parity() {
    use rocx_contracts::FormValidationRule;
    use rocx_layout::{IncrementalLayoutCache, layout_document_incremental};
    use rocx_store::{
        ContentControlKind, ContentControlListItem, ContentControlValue, StoryScope,
        TransactionOptions, TreeDocOp, TreePackageStore,
    };

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:p><w:r><w:t>BodyText </w:t></w:r></w:p>
                <w:p><w:r><w:t>RichBlock</w:t></w:r></w:p>
                <w:tbl>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>CellChk </w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>CellPick</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>DateSlot </w:t></w:r></w:p>
                <w:p><w:r><w:t>PicSlot</w:t></w:r></w:p>
            </w:body>
        </w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings, None, None);
    let mut store = TreePackageStore::new(pkg);
    let paras = store.body().index().paragraphs().to_vec();
    let p_body = paras[0];
    let p_rich = paras[1];
    let p_cell_a = paras[2];
    let p_cell_b = paras[3];
    let p_date = paras[4];
    let p_pic = paras[5];

    let created = store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertContentControl {
                    anchor_id: p_body,
                    range: Some((0, 8)),
                    kind: ContentControlKind::PlainText,
                    alias: Some("Email".to_owned()),
                    tag: Some("email".to_owned()),
                    lock: None,
                    placeholder: Some("a@b.com".to_owned()),
                    tab_index: Some(1),
                    required: true,
                    validation: Some(FormValidationRule::Email),
                    insert_after: true,
                },
                TreeDocOp::InsertContentControl {
                    anchor_id: p_rich,
                    range: None,
                    kind: ContentControlKind::RichText,
                    alias: Some("Notes".to_owned()),
                    tag: None,
                    lock: None,
                    placeholder: None,
                    tab_index: Some(2),
                    required: false,
                    validation: None,
                    insert_after: true,
                },
                TreeDocOp::InsertContentControl {
                    anchor_id: p_cell_a,
                    range: Some((0, 7)),
                    kind: ContentControlKind::Checkbox { checked: true },
                    alias: Some("CellAgree".to_owned()),
                    tag: None,
                    lock: None,
                    placeholder: None,
                    tab_index: Some(3),
                    required: false,
                    validation: None,
                    insert_after: true,
                },
                TreeDocOp::InsertContentControl {
                    anchor_id: p_cell_b,
                    range: Some((0, 8)),
                    kind: ContentControlKind::Dropdown {
                        items: vec![
                            ContentControlListItem {
                                display_text: "Gold".to_owned(),
                                value: "gold".to_owned(),
                            },
                            ContentControlListItem {
                                display_text: "Silver".to_owned(),
                                value: "silver".to_owned(),
                            },
                        ],
                        combo_box: true,
                    },
                    alias: Some("Tier".to_owned()),
                    tag: None,
                    lock: None,
                    placeholder: None,
                    tab_index: Some(4),
                    required: false,
                    validation: None,
                    insert_after: true,
                },
                TreeDocOp::InsertContentControl {
                    anchor_id: p_date,
                    range: Some((0, 8)),
                    kind: ContentControlKind::Date {
                        format: Some("yyyy-MM-dd".to_owned()),
                        locale: Some("en-US".to_owned()),
                    },
                    alias: Some("Date".to_owned()),
                    tag: None,
                    lock: None,
                    placeholder: None,
                    tab_index: Some(5),
                    required: false,
                    validation: None,
                    insert_after: true,
                },
                TreeDocOp::InsertContentControl {
                    anchor_id: p_pic,
                    range: Some((0, 7)),
                    kind: ContentControlKind::Picture,
                    alias: Some("Logo".to_owned()),
                    tag: None,
                    lock: None,
                    placeholder: None,
                    tab_index: Some(6),
                    required: false,
                    validation: None,
                    insert_after: true,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("insert 6 SDTs")
        .created_nodes;
    let email_sdt = created[0];
    // Mark email SDT invalid first to inspect layout validation_error propagation.
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetContentControlValue {
                sdt_id: email_sdt,
                value: ContentControlValue::Text("not-an-email".to_owned()),
            }],
            TransactionOptions::interactive(),
        )
        .expect("set invalid email");

    let measurer = bundled_measurer();
    let mut cache = IncrementalLayoutCache::new();
    let layout_bad = layout_document_incremental(
        store.package(),
        &measurer,
        None,
        &LayoutOptions::default(),
        &mut cache,
        None,
    )
    .expect("layout bad email");
    let full_bad =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("full bad");
    assert_eq!(layout_bad.layout_hash(), full_bad.layout_hash());

    let mut all_controls = Vec::new();
    for blk in layout_bad.pages[0].columns[0].blocks.iter() {
        match blk {
            BlockBox::Paragraph(p) => all_controls.extend(p.sdt_controls.iter().cloned()),
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        for cb in cell.blocks.iter() {
                            if let BlockBox::Paragraph(cp) = cb {
                                all_controls.extend(cp.sdt_controls.iter().cloned());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    assert_eq!(all_controls.len(), 6);
    for c in &all_controls {
        assert!(
            c.rect.width() > 4.0 && c.rect.height() > 8.0,
            "bad rect for {:?}",
            c
        );
    }
    let email_box = all_controls
        .iter()
        .find(|c| c.node_id == email_sdt)
        .unwrap();
    assert!(email_box.validation_error.is_some());
    assert_eq!(email_box.tab_index, Some(1));
    let combo_box = all_controls
        .iter()
        .find(|c| c.control_kind.as_ref() == "comboBox")
        .unwrap();
    assert_eq!(combo_box.items.len(), 2);
    assert_eq!(combo_box.tab_index, Some(4));
    let date_box = all_controls
        .iter()
        .find(|c| c.control_kind.as_ref() == "date")
        .unwrap();
    assert_eq!(date_box.date_format.as_deref(), Some("yyyy-MM-dd"));

    // Fix email -> incremental hash matches full hash and validation_error clears.
    let fix_chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetContentControlValue {
                sdt_id: email_sdt,
                value: ContentControlValue::Text("valid@example.com".to_owned()),
            }],
            TransactionOptions::interactive(),
        )
        .expect("fix email");
    let inc_ok = layout_document_incremental(
        store.package(),
        &measurer,
        None,
        &LayoutOptions::default(),
        &mut cache,
        Some(&fix_chg),
    )
    .expect("inc fixed");
    let full_ok = layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
        .expect("full fixed");
    assert_eq!(inc_ok.layout_hash(), full_ok.layout_hash());
    let ps_ok = page_paragraphs(&full_ok, 0);
    assert!(ps_ok[0].sdt_controls[0].validation_error.is_none());
}

#[test]
fn multi_paragraph_block_sdt_validates_full_content_and_matches_d12_parity() {
    use rocx_layout::{IncrementalLayoutCache, layout_document_incremental};
    use rocx_store::{StoryScope, TransactionOptions, TreeDocOp, TreePackageStore};

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:sdt>
                    <w:sdtPr>
                        <w:alias w:val="Notes"/>
                        <w:tag w:val="notes"/>
                    </w:sdtPr>
                    <w:sdtContent>
                        <w:p/>
                        <w:p><w:r><w:t>Second line</w:t></w:r></w:p>
                    </w:sdtContent>
                </w:sdt>
            </w:body>
        </w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings, None, None);
    let mut store = TreePackageStore::new(pkg);

    let sdt_id = store
        .package()
        .main_part()
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("body"))
        .and_then(|body| {
            body.children
                .iter()
                .filter_map(|n| n.as_element())
                .find(|e| e.is_wml("sdt"))
        })
        .expect("block sdt")
        .id;
    let paras = store.body().index().paragraphs().to_vec();
    assert_eq!(paras.len(), 2);
    let p2 = paras[1];

    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetContentControlProperties {
                sdt_id,
                alias: None,
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: Some(Some(1)),
                required: Some(true),
                validation: None,
                kind: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("mark block sdt required");

    let measurer = bundled_measurer();
    let mut cache = IncrementalLayoutCache::new();
    let inc_populated = layout_document_incremental(
        store.package(),
        &measurer,
        None,
        &LayoutOptions::default(),
        &mut cache,
        None,
    )
    .expect("inc populated");
    let full_populated =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("full populated");
    assert_eq!(inc_populated.layout_hash(), full_populated.layout_hash());

    let ps_pop = page_paragraphs(&inc_populated, 0);
    assert_eq!(ps_pop.len(), 2);
    for p in &ps_pop {
        assert_eq!(p.sdt_controls.len(), 1);
        assert_eq!(
            p.sdt_controls[0].validation_error, None,
            "empty first paragraph must not false-fail required validation when paragraph 2 has text"
        );
        assert_eq!(p.sdt_controls[0].display_value.as_ref(), "Second line");
    }

    // Clear second paragraph incrementally -> both paragraphs must report required error
    // and incremental layout hash must match full layout hash.
    let clear_chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::DeleteText {
                paragraph_id: p2,
                start: 0,
                end: 11,
            }],
            TransactionOptions::interactive(),
        )
        .expect("clear p2");
    let inc_empty = layout_document_incremental(
        store.package(),
        &measurer,
        None,
        &LayoutOptions::default(),
        &mut cache,
        Some(&clear_chg),
    )
    .expect("inc empty");
    let full_empty =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("full empty");
    assert_eq!(inc_empty.layout_hash(), full_empty.layout_hash());

    let ps_empty = page_paragraphs(&inc_empty, 0);
    for p in &ps_empty {
        assert!(
            p.sdt_controls[0].validation_error.is_some(),
            "clearing paragraph 2 must update paragraph 1's validation error incrementally"
        );
    }
}

#[test]
fn auto_hyphenation_splits_long_words_with_zero_utf16_sync_and_suppress_flag() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t xml:space="preserve">Hello internationalization world</w:t></w:r></w:p>
            <w:p><w:pPr><w:suppressAutoHyphens/></w:pPr><w:r><w:t xml:space="preserve">Hello internationalization world</w:t></w:r></w:p>
            <w:p><w:r><w:t xml:space="preserve">Alpha internationalization Beta electroencephalography Gamma uncharacteristically Delta</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="2880" w:h="15840"/><w:pgMar w:top="720" w:right="360" w:bottom="720" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let base_pkg = build_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();

    // Default (auto_hyphenation: false) has zero synthetic hyphens.
    let default_layout =
        layout_document_full(&base_pkg, &measurer, None, &LayoutOptions::default())
            .expect("default layout");
    let def_ps = page_paragraphs(&default_layout, 0);
    assert!(def_ps[0].lines.iter().all(|l| !l.ended_with_hyphen));

    // Enable auto_hyphenation (unlimited consecutive).
    let mut store = TreePackageStore::new(base_pkg);
    let enabled_unlimited = HyphenationSettings {
        auto_hyphenation: true,
        hyphenation_zone_twips: 360,
        consecutive_hyphen_limit: 0,
        ..HyphenationSettings::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(enabled_unlimited),
            TransactionOptions::interactive(),
        )
        .expect("enable auto hyphenation");

    for mode in [
        ParagraphComposerMode::Greedy,
        ParagraphComposerMode::MultiLine,
    ] {
        let opts = LayoutOptions {
            paragraph_composer: Some(mode),
            ..LayoutOptions::default()
        };
        let layout = layout_document_full(store.package(), &measurer, None, &opts)
            .expect("auto-hyphenated layout");
        let ps = page_paragraphs(&layout, 0);
        let p_hyph = ps[0];
        let p_supp = ps[1];

        // Paragraph 1 splits "internationalization" on line 0 with a SyntheticHyphen run of utf16_len == 0.
        assert!(
            p_hyph.lines.len() >= 2,
            "[{mode:?}] expected >= 2 lines for hyphenated paragraph"
        );
        assert!(
            p_hyph.lines[0].ended_with_hyphen,
            "[{mode:?}] line 0 must set ended_with_hyphen=true"
        );
        let syn = p_hyph.lines[0]
            .runs
            .iter()
            .find(|r| r.kind == PositionedRunKind::SyntheticHyphen)
            .expect("synthetic hyphen run on line 0");
        assert_eq!(
            syn.utf16_len, 0,
            "synthetic hyphen must carry utf16_len == 0"
        );
        assert!(!syn.glyphs.is_empty());
        assert!(syn.width_pt > 0.0);
        assert!(syn.glyphs.iter().all(|g| g.utf16_len == 0));

        // Line 1 starts cleanly at the split UTF-16 offset without off-by-one shift.
        let split_u16 = p_hyph.lines[0].utf16_end;
        assert_eq!(p_hyph.lines[1].utf16_start, split_u16);
        assert!(
            split_u16 > 6 && split_u16 < "Hello internationalization".encode_utf16().count() as u32,
            "[{mode:?}] expected split inside 'internationalization', got {split_u16}"
        );

        // Caret & hit-testing on line 2 remain 100% synced with OOXML text offsets.
        let line1_mid_u16 = split_u16 + 2;
        let caret_mid = caret_at(
            &layout,
            &CaretPosition {
                part_id: p_hyph.part_id.clone(),
                paragraph_id: p_hyph.paragraph_id,
                utf16_offset: line1_mid_u16,
            },
        )
        .expect("caret on line 1");
        let hit = hit_test(
            &layout,
            caret_mid.page_index,
            kurbo::Point::new(
                caret_mid.x_pt + 0.5,
                caret_mid.y_pt + caret_mid.height_pt * 0.5,
            ),
            HitTestScope::Body,
        )
        .expect("hit test on line 1");
        assert_eq!(hit.target_kind, HitTargetKind::Text);
        assert!(
            (hit.position.utf16_offset as i32 - line1_mid_u16 as i32).abs() <= 1,
            "[{mode:?}] expected hit offset near {line1_mid_u16}, got {}",
            hit.position.utf16_offset
        );
        let sel = selection_rects(
            &layout,
            &CaretPosition {
                part_id: p_hyph.part_id.clone(),
                paragraph_id: p_hyph.paragraph_id,
                utf16_offset: split_u16,
            },
            &CaretPosition {
                part_id: p_hyph.part_id.clone(),
                paragraph_id: p_hyph.paragraph_id,
                utf16_offset: split_u16 + 4,
            },
        );
        assert_eq!(sel.len(), 1);

        // Paragraph 2 (<w:suppressAutoHyphens/>) must not hyphenate.
        assert!(
            p_supp.lines.iter().all(|l| !l.ended_with_hyphen
                && l.runs
                    .iter()
                    .all(|r| r.kind != PositionedRunKind::SyntheticHyphen)),
            "[{mode:?}] suppressAutoHyphens must prevent synthetic hyphens"
        );
    }

    // consecutive_hyphen_limit: 1 prevents two consecutive hyphenated lines.
    let limited = HyphenationSettings {
        consecutive_hyphen_limit: 1,
        ..enabled_unlimited
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(limited),
            TransactionOptions::interactive(),
        )
        .expect("set consecutive limit 1");
    for mode in [
        ParagraphComposerMode::Greedy,
        ParagraphComposerMode::MultiLine,
    ] {
        let opts = LayoutOptions {
            paragraph_composer: Some(mode),
            ..LayoutOptions::default()
        };
        let layout = layout_document_full(store.package(), &measurer, None, &opts)
            .expect("limited hyphenation");
        let p_multi = page_paragraphs(&layout, 0)[2];
        assert!(
            p_multi.lines.iter().any(|l| l.ended_with_hyphen),
            "[{mode:?}] expected at least one hyphenated line"
        );
        for pair in p_multi.lines.windows(2) {
            assert!(
                !(pair[0].ended_with_hyphen && pair[1].ended_with_hyphen),
                "[{mode:?}] consecutive_hyphen_limit=1 violated on adjacent lines {} and {}",
                pair[0].line_index,
                pair[1].line_index
            );
        }
    }
}

#[test]
fn hyphenation_across_page_move_line_and_move_word_and_word_spacing() {
    // 1) MoveLine & MoveWord across a page break + single-line page infinite-loop guard.
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc_multi_line_pg = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t xml:space="preserve">First line is quite nice. Hello internationalization gamma delta epsilon zeta eta theta iota kappa.</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="2880" w:h="1500"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let base_pkg = build_pkg(&doc_multi_line_pg, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let mut store = TreePackageStore::new(base_pkg);

    let hyph_allow = HyphenationSettings {
        auto_hyphenation: true,
        hyphenation_zone_twips: 100,
        across_page_rule: HyphenationAcrossPageRule::Allow,
        ..HyphenationSettings::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(hyph_allow),
            TransactionOptions::interactive(),
        )
        .expect("allow rule");
    let allow_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("allow layout");
    assert!(allow_layout.total_pages() >= 2);
    let allow_p0 = page_paragraphs(&allow_layout, 0)[0];
    let allow_p0_lines = allow_p0.lines.len();
    assert!(
        allow_p0.lines.last().is_some_and(|l| l.ended_with_hyphen),
        "setup requires page 1's final line under Allow to end with a hyphen"
    );

    // MoveLine moves the hyphenated final line of page 1 intact onto page 2.
    let hyph_move_line = HyphenationSettings {
        across_page_rule: HyphenationAcrossPageRule::MoveLine,
        ..hyph_allow
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(hyph_move_line),
            TransactionOptions::interactive(),
        )
        .expect("moveLine rule");
    let ml_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("moveLine layout");
    assert!(ml_layout.total_pages() >= 2);
    let ml_p0 = page_paragraphs(&ml_layout, 0)[0];
    let ml_p1 = page_paragraphs(&ml_layout, 1)[0];
    assert_eq!(ml_p0.lines.len(), allow_p0_lines - 1);
    assert!(!ml_p0.lines.last().unwrap().ended_with_hyphen);
    assert!(ml_p1.lines[0].ended_with_hyphen);

    // MoveWord moves only the split word whole onto page 2 while keeping preceding words on page 1.
    let hyph_move_word = HyphenationSettings {
        across_page_rule: HyphenationAcrossPageRule::MoveWord,
        ..hyph_allow
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(hyph_move_word),
            TransactionOptions::interactive(),
        )
        .expect("moveWord rule");
    let mw_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("moveWord layout");
    assert!(mw_layout.total_pages() >= 2);
    let mw_p0 = page_paragraphs(&mw_layout, 0)[0];
    let mw_p1 = page_paragraphs(&mw_layout, 1)[0];
    assert_eq!(mw_p0.lines.len(), allow_p0_lines);
    let mw_last_line = mw_p0.lines.last().unwrap();
    assert!(!mw_last_line.ended_with_hyphen);
    assert!(
        mw_last_line
            .runs
            .iter()
            .all(|r| r.kind != PositionedRunKind::SyntheticHyphen)
    );
    let full_text = "First line is quite nice. Hello internationalization gamma delta epsilon zeta eta theta iota kappa.";
    let word_start_u16 = full_text.find("internationalization").unwrap() as u32;
    assert_eq!(mw_p1.lines[0].utf16_start, word_start_u16);

    // Single-line page guard under MoveLine: must terminate without infinite loop.
    let doc_single_line_pg = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t xml:space="preserve">Hello internationalization beta</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="2880" w:h="1440"/><w:pgMar w:top="520" w:right="360" w:bottom="520" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let mut single_store = TreePackageStore::new(build_pkg(
        &doc_single_line_pg,
        &styles,
        &settings,
        None,
        None,
    ));
    single_store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(hyph_move_line),
            TransactionOptions::interactive(),
        )
        .expect("single-line moveLine");
    let single_layout = layout_document_full(
        single_store.package(),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("single-line page MoveLine must terminate");
    assert!(single_layout.total_pages() >= 2);

    // 2) WordSpacingControl adjusts justified glyph positions deterministically.
    let doc_just = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:t xml:space="preserve">One two three four five six seven eight nine ten</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="4000" w:h="15840"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
        </w:body></w:document>"#
    );
    let mut just_store =
        TreePackageStore::new(build_pkg(&doc_just, &styles, &settings, None, None));
    let just_default = layout_document_full(
        just_store.package(),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("default justified");
    let ws_ctrl = HyphenationSettings {
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 80,
            desired_pct: 100,
            max_pct: 120,
        },
        ..HyphenationSettings::default()
    };
    just_store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(ws_ctrl),
            TransactionOptions::interactive(),
        )
        .expect("enable word spacing");
    let just_ws_a = layout_document_full(
        just_store.package(),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("word-spacing justified A");
    let just_ws_b = layout_document_full(
        just_store.package(),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("word-spacing justified B");

    assert_eq!(just_ws_a.layout_hash(), just_ws_b.layout_hash());
    let def_line0 = &page_paragraphs(&just_default, 0)[0].lines[0];
    let ws_line0 = &page_paragraphs(&just_ws_a, 0)[0].lines[0];
    let def_last_glyph_x = def_line0.runs.last().unwrap().glyphs.last().unwrap().x_pt;
    let ws_last_glyph_x = ws_line0.runs.last().unwrap().glyphs.last().unwrap().x_pt;
    assert_ne!(
        def_last_glyph_x, ws_last_glyph_x,
        "WordSpacingControl max_pct=120 must bound justified glyph positions compared to uncapped default"
    );
    assert_ne!(just_default.layout_hash(), just_ws_a.layout_hash());
}

#[test]
fn list_indentation_precedence_and_codeblock_shading_joining() {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/></Relationships>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:pPr><w:spacing w:after="120" w:line="240" w:lineRule="auto"/></w:pPr>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="ListParagraph">
                <w:name w:val="List Paragraph"/>
                <w:basedOn w:val="Normal"/>
                <w:pPr><w:ind w:left="720"/><w:contextualSpacing/></w:pPr>
            </w:style>
            <w:style w:type="paragraph" w:customStyle="1" w:styleId="Code">
                <w:name w:val="Code"/>
                <w:basedOn w:val="ListParagraph"/>
                <w:pPr><w:numPr><w:numId w:val="3"/></w:numPr></w:pPr>
            </w:style>
            <w:style w:type="paragraph" w:customStyle="1" w:styleId="itemList">
                <w:name w:val="item List"/>
                <w:basedOn w:val="Code"/>
                <w:pPr><w:tabs><w:tab w:val="left" w:pos="4820"/></w:tabs><w:jc w:val="left"/></w:pPr>
            </w:style>
            <w:style w:type="paragraph" w:customStyle="1" w:styleId="Codeblock">
                <w:name w:val="Codeblock"/>
                <w:basedOn w:val="Code"/>
                <w:pPr>
                    <w:numPr><w:numId w:val="0"/></w:numPr>
                    <w:pBdr>
                        <w:top w:val="single" w:sz="4" w:space="2" w:color="auto"/>
                        <w:left w:val="single" w:sz="4" w:space="2" w:color="auto"/>
                        <w:bottom w:val="single" w:sz="4" w:space="2" w:color="auto"/>
                        <w:right w:val="single" w:sz="4" w:space="2" w:color="auto"/>
                    </w:pBdr>
                    <w:shd w:val="clear" w:color="auto" w:fill="D9D9D9"/>
                    <w:spacing w:after="0" w:line="240" w:lineRule="auto"/>
                </w:pPr>
            </w:style>
        </w:styles>"#
    );
    let num_xml = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
            <w:abstractNum w:abstractNumId="1">
                <w:lvl w:ilvl="0">
                    <w:start w:val="1"/>
                    <w:numFmt w:val="bullet"/>
                    <w:pStyle w:val="Code"/>
                    <w:lvlText w:val="•"/>
                    <w:lvlJc w:val="left"/>
                    <w:pPr><w:ind w:left="1098" w:hanging="360"/></w:pPr>
                </w:lvl>
            </w:abstractNum>
            <w:num w:numId="3"><w:abstractNumId w:val="1"/></w:num>
        </w:numbering>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:pStyle w:val="itemList"/></w:pPr><w:r><w:t>Inherited numbering indent item</w:t></w:r></w:p>
            <w:p>
                <w:pPr><w:pStyle w:val="itemList"/><w:ind w:left="709"/></w:pPr>
                <w:r><w:t>Direct left override wraps cleanly to the same left indent across multiple words in a narrow column test paragraph</w:t></w:r>
            </w:p>
            <w:p>
                <w:pPr><w:pStyle w:val="itemList"/><w:ind w:left="0" w:hanging="0"/></w:pPr>
                <w:r><w:t>Zero override</w:t></w:r>
            </w:p>
            <w:p><w:pPr><w:pStyle w:val="Codeblock"/></w:pPr><w:r><w:t>line 1</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Codeblock"/></w:pPr><w:r><w:t>line 2</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Codeblock"/></w:pPr><w:r><w:t>line 3</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="5040" w:h="15840"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
        </w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/numbering.xml".to_owned(), num_xml.as_bytes()),
    ])
    .expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let paras = page_paragraphs(&layout, 0);
    assert_eq!(paras.len(), 6);

    let margin_x0 = 36.0;
    // P0: Normal -> ListParagraph(720) -> Code(numId=3 -> left=1098=54.9pt, hanging=360=18pt) -> itemList
    let p0_marker_x = paras[0].lines[0].runs[0].x_pt - margin_x0;
    let p0_text_x = paras[0].lines[0].runs[1].x_pt - margin_x0;
    assert!((p0_marker_x - 36.9).abs() < 0.2, "marker_x={p0_marker_x}");
    assert!((p0_text_x - 54.9).abs() < 0.2, "text_x={p0_text_x}");

    // P1: Direct w:ind left=709 (35.45pt), hanging inherited from numbering (18pt) -> marker=17.45, line 0 & line 1 text=35.45
    assert!(paras[1].lines.len() >= 2);
    let p1_marker_x = paras[1].lines[0].runs[0].x_pt - margin_x0;
    let p1_line0_text_x = paras[1].lines[0].runs[1].x_pt - margin_x0;
    let p1_line1_text_x = paras[1].lines[1].runs[0].x_pt - margin_x0;
    assert!(
        (p1_marker_x - 17.45).abs() < 0.2,
        "p1_marker_x={p1_marker_x}"
    );
    assert!(
        (p1_line0_text_x - 35.45).abs() < 0.2,
        "p1_line0_text_x={p1_line0_text_x}"
    );
    assert!(
        (p1_line1_text_x - 35.45).abs() < 0.2,
        "p1_line1_text_x={p1_line1_text_x}"
    );

    // P2: Direct w:ind left=0, hanging=0 explicitly overrides numbering to 0.
    let p2_marker_x = paras[2].lines[0].runs[0].x_pt - margin_x0;
    assert!(p2_marker_x.abs() < 0.2, "p2_marker_x={p2_marker_x}");

    // P3..P5: Codeblock suppresses numbering (resets inherited ListParagraph left=36pt to 0pt) and merges borders & shadings seamlessly.
    let p3_text_x = paras[3].lines[0].runs[0].x_pt - margin_x0;
    assert!(p3_text_x.abs() < 0.2, "p3_text_x={p3_text_x}");
    assert!((paras[3].shadings[0].rect.y1 - paras[4].shadings[0].rect.y0).abs() < 1e-6);
    assert!((paras[4].shadings[0].rect.y1 - paras[5].shadings[0].rect.y0).abs() < 1e-6);
    assert!(paras[3].shadings[0].rect.y0 < paras[3].content_rect.y0 - 1.5);
    assert!(paras[5].shadings[0].rect.y1 > paras[5].content_rect.y1 + 1.5);
    assert!(
        !paras[3]
            .borders
            .iter()
            .any(|b| b.edge == BorderEdgeKind::Bottom)
    );
    assert!(
        !paras[4]
            .borders
            .iter()
            .any(|b| b.edge == BorderEdgeKind::Top || b.edge == BorderEdgeKind::Bottom)
    );
    assert!(
        paras[5]
            .borders
            .iter()
            .any(|b| b.edge == BorderEdgeKind::Bottom)
    );
}

fn layout_codeblock_border_doc(body_paras: &str, page_h_twips: u32) -> rocx_layout::DocumentLayout {
    let ct = concat!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
        r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
        r#"<Default Extension="xml" ContentType="application/xml"/>"#,
        r#"<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>"#,
        r#"<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>"#,
        r#"<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>"#,
        r#"</Types>"#,
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:pPr><w:spacing w:after="120" w:line="240" w:lineRule="auto"/></w:pPr>
                <w:rPr><w:rFonts w:ascii="Carlito" w:hAnsi="Carlito"/><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:customStyle="1" w:styleId="Codeblock">
                <w:name w:val="Codeblock"/>
                <w:basedOn w:val="Normal"/>
                <w:pPr>
                    <w:pBdr>
                        <w:top w:val="single" w:sz="4" w:space="2" w:color="000000"/>
                        <w:left w:val="single" w:sz="4" w:space="2" w:color="000000"/>
                        <w:bottom w:val="single" w:sz="4" w:space="2" w:color="000000"/>
                        <w:right w:val="single" w:sz="4" w:space="2" w:color="000000"/>
                    </w:pBdr>
                    <w:shd w:val="clear" w:color="auto" w:fill="D9D9D9"/>
                    <w:spacing w:after="0" w:line="240" w:lineRule="auto"/>
                </w:pPr>
            </w:style>
            <w:style w:type="paragraph" w:customStyle="1" w:styleId="Tight">
                <w:name w:val="Tight"/>
                <w:basedOn w:val="Normal"/>
                <w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>
            </w:style>
        </w:styles>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            {body_paras}
            <w:sectPr><w:pgSz w:w="8640" w:h="{page_h_twips}"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
        </w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout")
}

#[test]
fn codeblock_group_across_page_break_suppresses_split_borders_and_preserves_following_spacing() {
    use std::fmt::Write as _;
    let mut body = String::new();
    for idx in 0..14 {
        let _ = writeln!(
            &mut body,
            r#"<w:p><w:pPr><w:pStyle w:val="Codeblock"/></w:pPr><w:r><w:t>line {idx}</w:t></w:r></w:p>"#
        );
    }
    body.push_str(
        r#"<w:p><w:pPr><w:pStyle w:val="Normal"/></w:pPr><w:r><w:t>Note: GUIDs are defined by drone provider.</w:t></w:r></w:p>"#,
    );
    // Page height 3240 twips = 162pt, top/bottom margins = 36pt -> 90pt printable height (~6-7 lines/page).
    let layout = layout_codeblock_border_doc(&body, 3240);
    assert!(
        layout.pages.len() >= 2,
        "expected multi-page split, got {} pages",
        layout.pages.len()
    );

    let p0 = page_paragraphs(&layout, 0);
    let p1 = page_paragraphs(&layout, 1);
    assert!(!p0.is_empty() && !p1.is_empty());

    // First paragraph on page 0 keeps Top border and has no Bottom border.
    assert!(p0[0].borders.iter().any(|b| b.edge == BorderEdgeKind::Top));
    assert!(
        !p0[0]
            .borders
            .iter()
            .any(|b| b.edge == BorderEdgeKind::Bottom)
    );

    // Last Codeblock on page 0 must suppress Bottom border across automatic page break.
    let p0_last = p0.last().expect("page 0 last");
    assert!(
        !p0_last
            .borders
            .iter()
            .any(|b| b.edge == BorderEdgeKind::Bottom)
    );
    assert!((p0_last.shadings[0].rect.y1 - p0_last.content_rect.y1).abs() < 1e-6);

    // First Codeblock on page 1 must suppress Top & Between borders.
    assert_eq!(p1[0].style_id.as_deref(), Some("Codeblock"));
    assert!(
        !p1[0]
            .borders
            .iter()
            .any(|b| matches!(b.edge, BorderEdgeKind::Top | BorderEdgeKind::Between))
    );
    assert!((p1[0].shadings[0].rect.y0 - p1[0].content_rect.y0).abs() < 1e-6);

    // Find Note paragraph across remaining pages and ensure it starts below final Codeblock bottom border.
    let mut prev_cb: Option<&rocx_layout::ParagraphBox> = None;
    let mut note_para: Option<&rocx_layout::ParagraphBox> = None;
    for page_idx in 0..layout.pages.len() {
        for para in page_paragraphs(&layout, page_idx) {
            if para.style_id.as_deref() == Some("Codeblock") {
                prev_cb = Some(para);
            } else if note_para.is_none() {
                note_para = Some(para);
            }
        }
    }
    let last_cb = prev_cb.expect("last Codeblock");
    let note = note_para.expect("Note paragraph");
    assert!(
        last_cb
            .borders
            .iter()
            .any(|b| b.edge == BorderEdgeKind::Bottom)
    );
    let bot_border = last_cb
        .borders
        .iter()
        .find(|b| b.edge == BorderEdgeKind::Bottom)
        .unwrap();
    assert!(
        note.content_rect.y0 >= bot_border.rect.y1 - 1e-6,
        "Note content_rect.y0={} overlaps bottom border y1={}",
        note.content_rect.y0,
        bot_border.rect.y1
    );
}

#[test]
fn single_bordered_paragraph_split_across_page_suppresses_inner_top_bottom_borders() {
    let words = "alpha beta gamma delta epsilon zeta eta theta ".repeat(35);
    let body = format!(
        r#"<w:p><w:pPr><w:pStyle w:val="Codeblock"/></w:pPr><w:r><w:t>{words}</w:t></w:r></w:p>"#
    );
    let layout = layout_codeblock_border_doc(&body, 3240);
    assert!(
        layout.pages.len() >= 2,
        "expected single bordered paragraph to split"
    );

    let p0 = page_paragraphs(&layout, 0);
    let p1 = page_paragraphs(&layout, 1);
    assert!(p0[0].borders.iter().any(|b| b.edge == BorderEdgeKind::Top));
    assert!(
        !p0[0]
            .borders
            .iter()
            .any(|b| b.edge == BorderEdgeKind::Bottom)
    );
    assert!(
        !p1[0]
            .borders
            .iter()
            .any(|b| matches!(b.edge, BorderEdgeKind::Top | BorderEdgeKind::Between))
    );
    if layout.pages.len() == 2 {
        assert!(
            p1[0]
                .borders
                .iter()
                .any(|b| b.edge == BorderEdgeKind::Bottom)
        );
    }
}

#[test]
fn bordered_paragraph_reserves_top_border_extent_at_page_top_and_after_zero_space() {
    let body = r#"
        <w:p><w:pPr><w:pStyle w:val="Tight"/></w:pPr><w:r><w:t>Before block</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Codeblock"/></w:pPr><w:r><w:t>Inside box</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Tight"/><w:pageBreakBefore/></w:pPr><w:r><w:t>Next page</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Codeblock"/><w:pageBreakBefore/></w:pPr><w:r><w:t>Top of page 3</w:t></w:r></w:p>
    "#;
    let layout = layout_codeblock_border_doc(body, 15840);
    assert_eq!(layout.pages.len(), 3);

    let p0 = page_paragraphs(&layout, 0);
    let tight_before = p0[0];
    let cb = p0[1];
    let cb_top = cb
        .borders
        .iter()
        .find(|b| b.edge == BorderEdgeKind::Top)
        .expect("top border");
    assert!(
        cb_top.rect.y0 >= tight_before.content_rect.y1 - 1e-6,
        "cb_top.rect.y0={} < prev content_rect.y1={}",
        cb_top.rect.y0,
        tight_before.content_rect.y1
    );

    let p2 = page_paragraphs(&layout, 2);
    let top_cb = p2[0];
    let page2_top_bdr = top_cb
        .borders
        .iter()
        .find(|b| b.edge == BorderEdgeKind::Top)
        .expect("page2 top border");
    assert!(
        page2_top_bdr.rect.y0 >= 36.0 - 1e-6,
        "top border y0={} intruded into top margin",
        page2_top_bdr.rect.y0
    );
}

#[test]
fn explicit_page_break_preserves_bottom_and_top_borders_for_same_group() {
    let body = r#"
        <w:p><w:pPr><w:pStyle w:val="Codeblock"/></w:pPr><w:r><w:t>Page 1 code</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Codeblock"/><w:pageBreakBefore/></w:pPr><w:r><w:t>Page 2 code</w:t></w:r></w:p>
    "#;
    let layout = layout_codeblock_border_doc(body, 15840);
    assert_eq!(layout.pages.len(), 2);

    let p0 = page_paragraphs(&layout, 0);
    let p1 = page_paragraphs(&layout, 1);
    assert!(
        p0[0]
            .borders
            .iter()
            .any(|b| b.edge == BorderEdgeKind::Bottom)
    );
    assert!(p1[0].borders.iter().any(|b| b.edge == BorderEdgeKind::Top));
}

#[test]
fn numid_zero_resets_left_and_first_line_indents_while_preserving_right_and_local_ind() {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/></Relationships>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:docDefaults>
                <w:pPrDefault><w:pPr><w:ind w:left="200"/><w:spacing w:after="0"/></w:pPr></w:pPrDefault>
            </w:docDefaults>
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="ListParagraph">
                <w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/>
                <w:pPr><w:ind w:left="720"/></w:pPr>
            </w:style>
            <w:style w:type="paragraph" w:customStyle="1" w:styleId="Code">
                <w:name w:val="Code"/><w:basedOn w:val="ListParagraph"/>
                <w:pPr><w:numPr><w:numId w:val="3"/></w:numPr></w:pPr>
            </w:style>
            <w:style w:type="paragraph" w:customStyle="1" w:styleId="Codeblock">
                <w:name w:val="Codeblock"/><w:basedOn w:val="Code"/>
                <w:pPr><w:numPr><w:numId w:val="0"/></w:numPr></w:pPr>
            </w:style>
            <w:style w:type="paragraph" w:customStyle="1" w:styleId="RightAndLeftBase">
                <w:name w:val="RightAndLeftBase"/><w:basedOn w:val="Normal"/>
                <w:pPr><w:ind w:left="720" w:right="1440" w:firstLine="360"/></w:pPr>
            </w:style>
            <w:style w:type="paragraph" w:customStyle="1" w:styleId="SuppressedRight">
                <w:name w:val="SuppressedRight"/><w:basedOn w:val="RightAndLeftBase"/>
                <w:pPr><w:numPr><w:numId w:val="0"/></w:numPr><w:jc w:val="right"/></w:pPr>
            </w:style>
            <w:style w:type="paragraph" w:customStyle="1" w:styleId="SuppressedLocalInd">
                <w:name w:val="SuppressedLocalInd"/><w:basedOn w:val="RightAndLeftBase"/>
                <w:pPr><w:ind w:left="360"/><w:numPr><w:numId w:val="0"/></w:numPr></w:pPr>
            </w:style>
            <w:style w:type="paragraph" w:customStyle="1" w:styleId="DocDefSuppressed">
                <w:name w:val="DocDefSuppressed"/><w:basedOn w:val="Normal"/>
                <w:pPr><w:numPr><w:numId w:val="0"/></w:numPr></w:pPr>
            </w:style>
            <w:style w:type="paragraph" w:customStyle="1" w:styleId="ChildOfLP">
                <w:name w:val="ChildOfLP"/><w:basedOn w:val="ListParagraph"/>
            </w:style>
            <w:style w:type="paragraph" w:customStyle="1" w:styleId="ReEnabledList">
                <w:name w:val="ReEnabledList"/><w:basedOn w:val="Codeblock"/>
                <w:pPr><w:numPr><w:numId w:val="3"/></w:numPr></w:pPr>
            </w:style>
        </w:styles>"#
    );
    let num_xml = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
            <w:abstractNum w:abstractNumId="1">
                <w:lvl w:ilvl="0">
                    <w:start w:val="1"/><w:numFmt w:val="bullet"/><w:pStyle w:val="Code"/>
                    <w:lvlText w:val="-"/><w:lvlJc w:val="left"/>
                    <w:pPr><w:ind w:left="1098" w:hanging="360"/></w:pPr>
                </w:lvl>
            </w:abstractNum>
            <w:num w:numId="3"><w:abstractNumId w:val="1"/></w:num>
        </w:numbering>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>P0 docDefaults 10pt</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Codeblock"/></w:pPr><w:r><w:t>P1 Codeblock zero</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="SuppressedRight"/></w:pPr><w:r><w:t>P2 Right preserved</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="SuppressedLocalInd"/></w:pPr><w:r><w:t>P3 Same pPr ind</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Code"/><w:numPr><w:numId w:val="0"/></w:numPr></w:pPr><w:r><w:t>P4 Direct numId 0</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="DocDefSuppressed"/></w:pPr><w:r><w:t>P5 DocDef suppressed</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="ChildOfLP"/></w:pPr><w:r><w:t>P6 ChildOfLP keeps 36pt</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="ReEnabledList"/></w:pPr><w:r><w:t>P7 Re-enabled list</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="RightAndLeftBase"/><w:jc w:val="left"/><w:ind w:left="500"/><w:numPr><w:numId w:val="0"/></w:numPr></w:pPr><w:r><w:t>P8 Direct ind + numId 0</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
        </w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/numbering.xml".to_owned(), num_xml.as_bytes()),
    ])
    .expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let paras = page_paragraphs(&layout, 0);
    assert_eq!(paras.len(), 9);

    let margin_l = 72.0;
    let margin_r_x = 11906.0 / 20.0 - 72.0;

    // P0: Normal inherits docDefaults left=200 twips = 10pt
    assert!((paras[0].lines[0].runs[0].x_pt - margin_l - 10.0).abs() < 0.2);
    // P1: Codeblock resets ListParagraph left=36pt to 0pt
    assert!((paras[1].lines[0].runs[0].x_pt - margin_l).abs() < 0.2);
    // P2: numId=0 preserves right indent 1440 twips = 72pt while clearing left/firstLine
    let p2_last_run = paras[2].lines[0].runs.last().expect("run");
    let p2_right_edge = p2_last_run.x_pt + p2_last_run.width_pt;
    assert!(
        (margin_r_x - p2_right_edge - 72.0).abs() < 0.5,
        "right_edge={p2_right_edge}"
    );
    // P3: Same pPr w:ind left=360 (18pt) overrides numId=0 reset, while inherited firstLine (18pt) is cleared
    assert!((paras[3].lines[0].runs[0].x_pt - margin_l - 18.0).abs() < 0.2);
    // P4: Direct numId=0 on Code paragraph resets indent to 0pt
    assert!((paras[4].lines[0].runs[0].x_pt - margin_l).abs() < 0.2);
    // P5: Style numId=0 resets docDefaults left=10pt to 0pt
    assert!((paras[5].lines[0].runs[0].x_pt - margin_l).abs() < 0.2);
    // P6: ChildOfLP without numPr keeps ListParagraph left=36pt
    assert!((paras[6].lines[0].runs[0].x_pt - margin_l - 36.0).abs() < 0.2);
    // P7: ReEnabledList after Codeblock applies numId=3 marker (36.9pt) and text (54.9pt)
    assert_eq!(paras[7].lines[0].runs.len(), 2);
    assert!((paras[7].lines[0].runs[0].x_pt - margin_l - 36.9).abs() < 0.2);
    assert!((paras[7].lines[0].runs[1].x_pt - margin_l - 54.9).abs() < 0.2);
    // P8: Direct pPr w:ind left=500 (25pt) + numId=0 keeps 25pt
    assert!((paras[8].lines[0].runs[0].x_pt - margin_l - 25.0).abs() < 0.2);
}

#[test]
fn justified_hanging_indent_tabbed_line_justifies_after_tab() {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:pPr><w:ind w:left="360" w:hanging="360"/><w:jc w:val="both"/></w:pPr>
                <w:r><w:t>1.</w:t><w:tab/><w:t>A Segunda Outorgante compromete-se a prestar servicos de desenvolvimento de software com diligencia e boa-fe ao longo do contrato inteiro.</w:t></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
        </w:body></w:document>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let paras = page_paragraphs(&layout, 0);
    assert_eq!(paras.len(), 1);
    let line0 = &paras[0].lines[0];
    assert!(
        paras[0].lines.len() >= 2,
        "paragraph must wrap to justify line 0"
    );

    let margin_l = 72.0;
    let margin_r_x = 11906.0 / 20.0 - 72.0;
    // Marker "1." remains anchored at margin_l (0pt relative)
    assert!(
        (line0.runs[0].x_pt - margin_l).abs() < 0.2,
        "marker x={}",
        line0.runs[0].x_pt
    );
    // Body run after tab remains anchored at margin_l + 18pt (360 twips)
    assert!(
        (line0.runs[1].x_pt - (margin_l + 18.0)).abs() < 0.2,
        "body x={}",
        line0.runs[1].x_pt
    );
    // Last non-space glyph on line 0 stretches flush to the right margin
    // ("A " is the start of run 1, so glyph 1 is the font's space glyph_id.)
    let space_gid = line0.runs[1].glyphs[1].glyph_id;
    let last_run = line0.runs.last().expect("last run");
    let right_edge = last_run.x_pt + last_run.width_pt;
    let last_ink = last_run
        .glyphs
        .iter()
        .rev()
        .find(|g| g.glyph_id != space_gid)
        .expect("non-space glyph");
    let trimmed_edge = f64::from(last_ink.x_pt) + f64::from(last_ink.advance_pt);
    assert!(
        (margin_r_x - trimmed_edge).abs() < 1.0,
        "expected line 0 justified flush right (margin_r_x={margin_r_x}, trimmed_edge={trimmed_edge}, raw={right_edge})"
    );
}

#[test]
fn suppress_auto_hyphens_prefers_whole_word_break_over_mid_token_punctuation() {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:pPr><w:suppressAutoHyphens/></w:pPr>
                <w:r><w:t>Hello \textcolor{{ins}}{{\uline{{#1}}}} world</w:t></w:r>
            </w:p>
            <w:p>
                <w:pPr><w:suppressAutoHyphens/></w:pPr>
                <w:r><w:t>Hello See 355(j)(5)(B)(iii)(gamma) now</w:t></w:r>
            </w:p>
            <w:p>
                <w:pPr><w:suppressAutoHyphens/></w:pPr>
                <w:r><w:t>Superlong\token{{without}}{{any}}{{spaces}}</w:t></w:r>
            </w:p>
            <w:p>
                <w:pPr><w:suppressAutoHyphens/></w:pPr>
                <w:r><w:t>Alpha Green—generated now</w:t></w:r>
            </w:p>
            <w:p>
                <w:pPr><w:suppressAutoHyphens/></w:pPr>
                <w:r><w:t>Hello world ( $value ) ok</w:t></w:r>
            </w:p>
            <w:p>
                <w:pPr><w:suppressAutoHyphens/></w:pPr>
                <w:r><w:t>Check this patent . . . end</w:t></w:r>
            </w:p>
            <w:p>
                <w:pPr><w:suppressAutoHyphens/></w:pPr>
                <w:r><w:t xml:space="preserve">See End Payor Pls. </w:t></w:r>
                <w:r><w:rPr><w:i/></w:rPr><w:t>Noerr-Pennington</w:t></w:r>
                <w:r><w:t xml:space="preserve"> Opp'n</w:t></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="3600" w:h="15840"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
        </w:body></w:document>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let paras = page_paragraphs(&layout, 0);
    assert_eq!(paras.len(), 7);

    // Whole-word break before `\textcolor{ins}{\uline{#1}}` and `355(j)(5)(B)(iii)`.
    let p0_l0 = &paras[0].lines[0];
    let p0_text = "Hello \\textcolor{ins}{\\uline{#1}} world";
    assert_eq!(
        p0_text[..p0_l0.utf16_end as usize].trim_end(),
        "Hello",
        "expected whole-word break before LaTeX macro"
    );
    let p1_l0 = &paras[1].lines[0];
    let p1_text = "Hello See 355(j)(5)(B)(iii)(gamma) now";
    assert_eq!(
        p1_text[..p1_l0.utf16_end as usize].trim_end(),
        "Hello See",
        "expected whole-word break before 355(j)(5)(B)(iii)(gamma)"
    );
    // Oversized token with no spaces still breaks instead of overflowing endlessly.
    assert!(paras[2].lines.len() >= 2);
    // Em-dash token breaks at whole-word boundary before `Green—generated`.
    if paras[3].lines.len() >= 2 {
        let p3_text = "Alpha Green—generated now";
        let end = paras[3].lines[0].utf16_end as usize;
        assert_eq!(
            p3_text[..end].trim_end(),
            "Alpha",
            "expected whole-word break before em-dash compound"
        );
    }
    // Line does not end right after `( `.
    if paras[4].lines.len() >= 2 {
        let p4_text = "Hello world ( $value ) ok";
        let end = paras[4].lines[0].utf16_end as usize;
        assert!(!p4_text[..end].trim_end().ends_with('('));
    }
    // Line does not break before ` .`.
    if paras[5].lines.len() >= 2 {
        let p5_text = "Check this patent . . . end";
        let end = paras[5].lines[0].utf16_end as usize;
        assert!(!p5_text[end..].starts_with('.'));
    }
    // Cross-atom styled hyphenated token (`Noerr-Pennington`) defers intact to line 2.
    assert!(paras[6].lines.len() >= 2, "expected paragraph to wrap");
    let p6_text = "See End Payor Pls. Noerr-Pennington Opp'n";
    let p6_end = paras[6].lines[0].utf16_end as usize;
    assert_eq!(
        p6_text[..p6_end].trim_end(),
        "See End Payor Pls.",
        "expected styled Noerr-Pennington to move intact to line 2"
    );
}
