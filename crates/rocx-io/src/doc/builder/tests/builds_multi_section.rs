use super::*;

#[test]
fn builds_multi_section_doc_with_inline_sectpr_header_once_and_non_section_page_breaks() {
    use rocx_contracts::{PartId, ResourceLimits};

    use crate::doc::sprm::{DocSectionProps, DocSectionRange};

    // Story CPs:
    // "Sec1\x0C" (0..5: 0x0C at cp=4 is section break 0)
    // "Mid\x0CPage\x0D" (5..14: 0x0C at cp=8 is ordinary page break; 0x0D at cp=13)
    // "Sec2Land\x0D" (14..23: trailing section 1 is landscape)
    let story = "Sec1\u{000C}Mid\u{000C}Page\rSec2Land\r";
    let units: Vec<u16> = story.encode_utf16().collect();
    let pieces: Vec<_> = (0..u32::try_from(units.len()).unwrap())
        .map(|cp| crate::doc::text::TextPiece {
            cp_start: cp,
            cp_end: cp + 1,
            fc_start: cp,
            compressed: true,
        })
        .collect();

    // Build PlcfHdd + header text right after body text so header_xml is produced cleanly.
    let full_units: Vec<u16> = format!("{story}Hdr\r").encode_utf16().collect();
    let body_len = u32::try_from(units.len()).unwrap();
    let hdr_len = u32::try_from(full_units.len()).unwrap() - body_len;
    let mut hdd_table = Vec::new();
    // 10 CPs (indices 0..=9), index 6 = 0..hdr_len
    for i in 0..=9 {
        let v = if i <= 6 { 0u32 } else { hdr_len };
        hdd_table.extend_from_slice(&v.to_le_bytes());
    }

    let sec0 = DocSectionProps {
        width_twips: 11_906,
        height_twips: 16_838,
        landscape: false,
        bkc: 2,
        ..DocSectionProps::default()
    };
    let sec1 = DocSectionProps {
        width_twips: 16_838,
        height_twips: 11_906,
        landscape: true,
        bkc: 0,
        ..DocSectionProps::default()
    };
    let fib = WordFib {
        is_ww8: true,
        n_fib: 0x00C1,
        table_stream_name: "1Table",
        f_complex: false,
        ww6_fc_min: 0,
        ww6_fc_mac: 0,
        ccp_text: body_len,
        ccp_ftn: 0,
        ccp_hdd: hdr_len,
        ccp_atn: 0,
        ccp_edn: 0,
        stsh: FcLcb::default(),
        plcffnd_ref: FcLcb::default(),
        plcffnd_txt: FcLcb::default(),
        plcfand_ref: FcLcb::default(),
        plcfand_txt: FcLcb::default(),
        plcfsed: FcLcb::default(),
        plcfhdd: FcLcb {
            fc: 0,
            lcb: u32::try_from(hdd_table.len()).unwrap(),
        },
        plcfbte_chpx: FcLcb::default(),
        plcfbte_papx: FcLcb::default(),
        sttbf_ffn: FcLcb::default(),
        dop: FcLcb::default(),
        clx: FcLcb::default(),
        plcfend_ref: FcLcb::default(),
        plcfend_txt: FcLcb::default(),
        plf_lst: FcLcb::default(),
        plf_lfo: FcLcb::default(),
    };
    let mut fmt =
        DocFormattingCatalog::parse(&[], &[], &[], &fib).expect("empty formatting catalog");
    fmt.section = sec0;
    fmt.sections = vec![
        DocSectionRange {
            end_cp: 5,
            props: sec0,
        },
        DocSectionRange {
            end_cp: body_len,
            props: sec1,
        },
    ];

    let text = DocTextStream {
        units: full_units,
        pieces,
    };
    let meta = DocCoreMetadata::default();
    let limits = ResourceLimits::DEFAULT;
    let cancel = CancellationToken::new();
    let mut warnings = WarningCollector::new(32);
    let pkg = build_ooxml_from_doc(
        &DocBuildInput {
            fib: &fib,
            table: &hdd_table,
            data_stream: &[],
            text: &text,
            fmt: &fmt,
            meta: &meta,
            limits: &limits,
            cancel: &cancel,
        },
        &mut warnings,
    )
    .expect("multi-section DOC package builds cleanly");
    pkg.validate_invariants().expect("valid OPC invariants");

    let doc_bytes = rocx_store::serialize_ooxml_part(
        pkg.part(&PartId::new("word/document.xml").unwrap())
            .unwrap(),
    )
    .unwrap();
    let xml = std::str::from_utf8(&doc_bytes).unwrap();
    assert_eq!(xml.matches("<w:sectPr>").count(), 2);
    assert_eq!(xml.matches("<w:headerReference").count(), 1);
    assert_eq!(xml.matches(r#"<w:br w:type="page"/>"#).count(), 1);
    assert!(xml.contains(r#"<w:pPr><w:sectPr><w:headerReference"#));
    assert!(xml.contains(r#"<w:type w:val="continuous"/>"#));
    assert!(xml.contains(r#"w:orient="landscape""#));
}

#[test]
fn write_ppr_and_sectpr_emit_line_spacing_and_section_margins() {
    use super::super::{write_ppr_xml, write_sect_pr_xml};
    use crate::doc::sprm::{DocParaProps, DocSectionProps};

    for (raw, expected) in [
        (Some((360, 1)), r#"w:line="360" w:lineRule="auto""#),
        (Some((300, 0)), r#"w:line="300" w:lineRule="atLeast""#),
        (Some((-240, 0)), r#"w:line="240" w:lineRule="exact""#),
        (Some((i16::MIN, 0)), r#"w:line="32768" w:lineRule="exact""#),
    ] {
        let pp = DocParaProps {
            space_before_twips: Some(120),
            space_after_twips: Some(80),
            line_spacing_raw: raw,
            ..DocParaProps::default()
        };
        let mut out = String::new();
        write_ppr_xml(&pp, &BTreeMap::new(), None, None, &mut out);
        assert!(
            out.contains(&format!(
                r#"<w:spacing w:before="120" w:after="80" {expected}/>"#
            )),
            "unexpected pPr output for {raw:?}: {out}"
        );
    }

    let zero_pp = DocParaProps {
        line_spacing_raw: Some((0, 0)),
        ..DocParaProps::default()
    };
    let mut zero_out = String::new();
    write_ppr_xml(&zero_pp, &BTreeMap::new(), None, None, &mut zero_out);
    assert!(zero_out.is_empty());

    let sec = DocSectionProps {
        mar_top: 1000,
        mar_bottom: 1200,
        mar_header: 567,
        mar_footer: 425,
        ..DocSectionProps::default()
    };
    let mut sec_out = String::new();
    write_sect_pr_xml(&sec, None, None, &mut sec_out);
    assert!(sec_out.contains(
            r#"<w:pgMar w:top="1000" w:right="1440" w:bottom="1200" w:left="1440" w:header="567" w:footer="425" w:gutter="0"/>"#
        ));

    let mismatched_land = DocSectionProps {
        width_twips: 8419,
        height_twips: 11906,
        landscape: true,
        ..DocSectionProps::default()
    };
    let mut land_out = String::new();
    write_sect_pr_xml(&mismatched_land, None, None, &mut land_out);
    assert!(land_out.contains(r#"<w:pgSz w:w="8419" w:h="11906"/>"#));
    assert!(!land_out.contains(r#"w:orient="landscape""#));

    let true_land = DocSectionProps {
        width_twips: 16838,
        height_twips: 11906,
        landscape: true,
        ..DocSectionProps::default()
    };
    let mut true_land_out = String::new();
    write_sect_pr_xml(&true_land, None, None, &mut true_land_out);
    assert!(true_land_out.contains(r#"<w:pgSz w:w="16838" w:h="11906" w:orient="landscape"/>"#));
}

#[test]
fn build_numbering_xml_emits_schema_ordered_lvl_ppr_tabs_and_bullets() {
    use super::super::{DocFormattingCatalog, WordFib, build_numbering_xml};
    use crate::doc::sprm::{DocListLevel, DocParaProps, DocTabStop};

    let fib = WordFib {
        is_ww8: false,
        n_fib: 0,
        table_stream_name: "1Table",
        f_complex: false,
        ww6_fc_min: 0,
        ww6_fc_mac: 0,
        ccp_text: 0,
        ccp_ftn: 0,
        ccp_hdd: 0,
        ccp_atn: 0,
        ccp_edn: 0,
        stsh: FcLcb::default(),
        plcffnd_ref: FcLcb::default(),
        plcffnd_txt: FcLcb::default(),
        plcfand_ref: FcLcb::default(),
        plcfand_txt: FcLcb::default(),
        plcfsed: FcLcb::default(),
        plcfhdd: FcLcb::default(),
        plcfbte_chpx: FcLcb::default(),
        plcfbte_papx: FcLcb::default(),
        sttbf_ffn: FcLcb::default(),
        dop: FcLcb::default(),
        clx: FcLcb::default(),
        plcfend_ref: FcLcb::default(),
        plcfend_txt: FcLcb::default(),
        plf_lst: FcLcb::default(),
        plf_lfo: FcLcb::default(),
    };
    let mut fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
    fmt.lists.lists.insert(
        42,
        vec![
            DocListLevel {
                nfc: 1,
                start_at: 2,
                jc: 2,
                ixch_follow: 1,
                text: "\u{0000}.\u{0001}".to_owned(),
                pap: DocParaProps {
                    left_indent_twips: Some(1391),
                    first_indent_twips: Some(-180),
                    tab_stops: vec![DocTabStop {
                        pos_twips: 1391,
                        jc: 6,
                        leader: 0,
                    }],
                    ..DocParaProps::default()
                },
            },
            DocListLevel {
                nfc: 23,
                start_at: 1,
                jc: 0,
                ixch_follow: 2,
                text: "\u{F0B7}".to_owned(),
                pap: DocParaProps {
                    left_indent_twips: Some(720),
                    first_indent_twips: Some(-360),
                    ..DocParaProps::default()
                },
            },
        ],
    );
    fmt.lists.lfo_to_lsid.push(42);

    let mut warnings = WarningCollector::new(16);
    let xml = build_numbering_xml(&fmt, &mut warnings)
        .unwrap()
        .expect("numbering xml present");
    assert!(xml.contains(
            r#"<w:lvl w:ilvl="0"><w:start w:val="2"/><w:numFmt w:val="upperRoman"/><w:suff w:val="space"/><w:lvlText w:val="%1.%2"/><w:lvlJc w:val="right"/><w:pPr><w:tabs><w:tab w:val="num" w:pos="1391"/></w:tabs><w:ind w:left="1391" w:hanging="180"/></w:pPr></w:lvl>"#
        ));
    assert!(xml.contains(
            r#"<w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:suff w:val="nothing"/><w:lvlText w:val="•"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl>"#
        ));
}

#[test]
fn emits_clear_tab_floating_tblp_pr_and_splits_style_name_aliases() {
    use super::super::{
        DocFormattingCatalog, DocInlineItem, DocParagraph, WordFib, build_styles_xml,
        render_table_group, write_ppr_xml, write_tblp_pr_xml,
    };
    use crate::doc::sprm::{
        DocCharProps, DocParaProps, DocStyleEntry, DocTabStop, DocTableFloatProps,
    };

    // 1) Clear tab stop (jc=5) omits leader and emits w:val="clear".
    let pp = DocParaProps {
        tab_stops: vec![
            DocTabStop {
                pos_twips: 4320,
                jc: 5,
                leader: 1,
            },
            DocTabStop {
                pos_twips: 8640,
                jc: 2,
                leader: 1,
            },
        ],
        ..DocParaProps::default()
    };
    let mut ppr_out = String::new();
    write_ppr_xml(&pp, &BTreeMap::new(), None, None, &mut ppr_out);
    assert!(ppr_out.contains(
            r#"<w:tabs><w:tab w:val="clear" w:pos="4320"/><w:tab w:val="right" w:pos="8640" w:leader="dot"/></w:tabs>"#
        ));

    // 2) Floating table emits <w:tblpPr .../> immediately before <w:tblW .../> for numeric & symbolic specs.
    let mut sym_out = String::new();
    write_tblp_pr_xml(
        DocTableFloatProps {
            pc: Some(0x50), // horzAnchor=margin (1), vertAnchor=page (1)
            dxa_abs: Some(-8),
            dya_abs: Some(-12),
            left_from_text: Some(180),
            top_from_text: None,
            right_from_text: Some(180),
            bottom_from_text: Some(-1),
        },
        &mut sym_out,
    );
    assert_eq!(
        sym_out,
        r#"<w:tblpPr w:leftFromText="180" w:rightFromText="180" w:vertAnchor="page" w:horzAnchor="margin" w:tblpXSpec="right" w:tblpYSpec="bottom"/>"#
    );

    let fib = WordFib {
        is_ww8: false,
        n_fib: 0,
        table_stream_name: "1Table",
        f_complex: false,
        ww6_fc_min: 0,
        ww6_fc_mac: 0,
        ccp_text: 0,
        ccp_ftn: 0,
        ccp_hdd: 0,
        ccp_atn: 0,
        ccp_edn: 0,
        stsh: FcLcb::default(),
        plcffnd_ref: FcLcb::default(),
        plcffnd_txt: FcLcb::default(),
        plcfand_ref: FcLcb::default(),
        plcfand_txt: FcLcb::default(),
        plcfsed: FcLcb::default(),
        plcfhdd: FcLcb::default(),
        plcfbte_chpx: FcLcb::default(),
        plcfbte_papx: FcLcb::default(),
        sttbf_ffn: FcLcb::default(),
        dop: FcLcb::default(),
        clx: FcLcb::default(),
        plcfend_ref: FcLcb::default(),
        plcfend_txt: FcLcb::default(),
        plf_lst: FcLcb::default(),
        plf_lfo: FcLcb::default(),
    };
    let mut fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
    let paras = vec![
        DocParagraph {
            para_props: DocParaProps {
                in_table: true,
                ..DocParaProps::default()
            },
            mark_chp: None,
            ends_cell: true,
            sect_pr: None,
            runs: vec![DocInlineItem::Text {
                text: "Date Revised:".to_owned(),
                chp: DocCharProps::default(),
            }],
        },
        DocParagraph {
            para_props: DocParaProps {
                in_table: true,
                is_ttp: true,
                table_col_edges_twips: vec![-108, 1163],
                table_col_widths_twips: vec![1271],
                table_float: DocTableFloatProps {
                    pc: Some(0xA0),
                    dxa_abs: Some(7921),
                    dya_abs: Some(6029),
                    left_from_text: Some(180),
                    ..DocTableFloatProps::default()
                },
                ..DocParaProps::default()
            },
            mark_chp: None,
            ends_cell: false,
            sect_pr: None,
            runs: Vec::new(),
        },
    ];
    let mut warnings = WarningCollector::new(16);
    let mut tbl_out = String::new();
    render_table_group(&paras, &fmt.styles, &fmt, &mut tbl_out, &mut warnings).unwrap();
    assert!(tbl_out.starts_with(
            r#"<w:tbl><w:tblPr><w:tblpPr w:leftFromText="180" w:vertAnchor="text" w:horzAnchor="page" w:tblpX="7921" w:tblpY="6029"/><w:tblW w:w="1271" w:type="dxa"/>"#
        ));

    // 3) Comma-separated style names split into <w:name> + <w:aliases>.
    fmt.styles.insert(
        15,
        DocStyleEntry {
            istd: 15,
            sti: 0x0FFE,
            based_on: None,
            is_para: true,
            name: "List Paragraph,Parágrafo".to_owned(),
            pap: DocParaProps::default(),
            chp: DocCharProps::default(),
        },
    );
    fmt.styles.insert(
        16,
        DocStyleEntry {
            istd: 16,
            sti: 0x0FFE,
            based_on: None,
            is_para: true,
            name: ",OnlyAlias".to_owned(),
            pap: DocParaProps::default(),
            chp: DocCharProps::default(),
        },
    );
    let styles_xml = build_styles_xml(&fmt, &mut warnings).unwrap();
    assert!(
        styles_xml.contains(r#"<w:name w:val="List Paragraph"/><w:aliases w:val="Parágrafo"/>"#)
    );
    assert!(styles_xml.contains(
            r#"<w:style w:type="paragraph" w:styleId="OnlyAlias"><w:name w:val="OnlyAlias"/><w:aliases w:val="OnlyAlias"/>"#
        ));
}

#[test]
fn emits_section_cols_and_column_break_characters() {
    use super::super::{
        DocBreakKind, DocFormattingCatalog, DocInlineItem, DocParagraph, WordFib, render_paragraph,
        write_sect_pr_xml,
    };
    use crate::doc::sprm::{DocParaProps, DocSectionProps};

    let sec = DocSectionProps {
        col_count: 2,
        col_space: 425,
        col_sep: true,
        ..DocSectionProps::default()
    };
    let mut sect_out = String::new();
    write_sect_pr_xml(&sec, None, None, &mut sect_out);
    assert!(sect_out.ends_with(r#"<w:cols w:num="2" w:space="425" w:sep="1"/></w:sectPr>"#));

    // Single-column default omits <w:cols>.
    let mut single_out = String::new();
    write_sect_pr_xml(&DocSectionProps::default(), None, None, &mut single_out);
    assert!(!single_out.contains("<w:cols"));

    // Column break item renders <w:br w:type="column"/>.
    let fib = WordFib {
        is_ww8: false,
        n_fib: 0,
        table_stream_name: "1Table",
        f_complex: false,
        ww6_fc_min: 0,
        ww6_fc_mac: 0,
        ccp_text: 0,
        ccp_ftn: 0,
        ccp_hdd: 0,
        ccp_atn: 0,
        ccp_edn: 0,
        stsh: FcLcb::default(),
        plcffnd_ref: FcLcb::default(),
        plcffnd_txt: FcLcb::default(),
        plcfand_ref: FcLcb::default(),
        plcfand_txt: FcLcb::default(),
        plcfsed: FcLcb::default(),
        plcfhdd: FcLcb::default(),
        plcfbte_chpx: FcLcb::default(),
        plcfbte_papx: FcLcb::default(),
        sttbf_ffn: FcLcb::default(),
        dop: FcLcb::default(),
        clx: FcLcb::default(),
        plcfend_ref: FcLcb::default(),
        plcfend_txt: FcLcb::default(),
        plf_lst: FcLcb::default(),
        plf_lfo: FcLcb::default(),
    };
    let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
    let para = DocParagraph {
        para_props: DocParaProps::default(),
        mark_chp: None,
        ends_cell: false,
        sect_pr: None,
        runs: vec![DocInlineItem::Break(DocBreakKind::Column)],
    };
    let mut p_out = String::new();
    let mut warnings = WarningCollector::new(8);
    let style_ids = super::super::build_style_id_map(&fmt.styles);
    render_paragraph(&para, &style_ids, &fmt, None, &mut p_out, &mut warnings).unwrap();
    assert_eq!(p_out, r#"<w:p><w:r><w:br w:type="column"/></w:r></w:p>"#);
}

#[test]
fn render_table_group_reconstructs_nested_table_inside_outer_cell_with_trailing_para() {
    let fib = empty_test_fib();
    let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
    let paras = vec![
        make_table_para(
            "OuterLeft",
            DocParaProps {
                itap: 1,
                ..Default::default()
            },
            true,
        ),
        make_table_para(
            "InnerA",
            DocParaProps {
                itap: 2,
                is_inner_table_cell: true,
                ..Default::default()
            },
            false,
        ),
        make_table_para(
            "InnerB",
            DocParaProps {
                itap: 2,
                is_inner_table_cell: true,
                ..Default::default()
            },
            false,
        ),
        make_table_para(
            "",
            DocParaProps {
                itap: 2,
                is_inner_table_cell: true,
                is_inner_ttp: true,
                table_col_edges_twips: vec![0, 1500, 3000],
                ..Default::default()
            },
            false,
        ),
        // No trailing depth-1 para before outer row end: must emit <w:p/> after inner </w:tbl>
        make_table_para(
            "",
            DocParaProps {
                itap: 1,
                is_ttp: true,
                table_col_edges_twips: vec![0, 4000, 8000],
                ..Default::default()
            },
            true,
        ),
    ];
    let mut out = String::new();
    let mut warnings = WarningCollector::new(8);
    render_table_group(&paras, &fmt.styles, &fmt, &mut out, &mut warnings).unwrap();
    assert_eq!(out.matches("<w:tbl>").count(), 2);
    assert!(out.contains("OuterLeft"));
    assert!(out.contains(r#"<w:gridCol w:w="1500"/><w:gridCol w:w="1500"/>"#));
    assert!(out.contains("InnerA"));
    assert!(out.contains("InnerB"));
    assert!(out.contains("</w:tbl><w:p/></w:tc>"));
}

#[test]
fn render_table_group_falls_back_to_paragraphs_beyond_max_nesting_depth() {
    let fib = empty_test_fib();
    let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
    let paras = [make_table_para(
        "DeepText",
        DocParaProps {
            itap: MAX_DOC_NESTED_TABLE_DEPTH + 2,
            is_inner_table_cell: true,
            ..Default::default()
        },
        false,
    )];
    let para_refs: Vec<&DocParagraph> = paras.iter().collect();
    let style_ids = super::super::build_style_id_map(&fmt.styles);
    let ctx = TableRenderCtx {
        style_ids: &style_ids,
        fmt: &fmt,
        depth: MAX_DOC_NESTED_TABLE_DEPTH,
    };
    let mut out = String::new();
    let mut warnings = WarningCollector::new(8);
    render_table_group_at_depth(&para_refs, &ctx, &mut out, &mut warnings).unwrap();
    assert_eq!(out.matches("<w:tbl>").count(), 1);
    assert!(out.contains("DeepText"));
}

#[test]
fn colliding_ww8_style_ids_disambiguate_consistently_between_styles_and_ppr() {
    let fib = empty_test_fib();
    let mut fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
    fmt.styles.insert(
        37,
        crate::doc::sprm::DocStyleEntry {
            istd: 37,
            sti: 0x0FFE,
            based_on: Some(0),
            is_para: true,
            name: "正文文本 2".to_owned(),
            pap: DocParaProps {
                jc: Some(1), // centered
                ..Default::default()
            },
            chp: DocCharProps::default(),
        },
    );
    fmt.styles.insert(
        53,
        crate::doc::sprm::DocStyleEntry {
            istd: 53,
            sti: 0x0FFE,
            based_on: Some(0),
            is_para: true,
            name: "正文首行缩进 2".to_owned(),
            pap: DocParaProps {
                jc: Some(0), // left
                first_indent_twips: Some(480),
                ..Default::default()
            },
            chp: DocCharProps::default(),
        },
    );
    fmt.styles.insert(
        54,
        crate::doc::sprm::DocStyleEntry {
            istd: 54,
            sti: 0x0FFE,
            based_on: Some(53),
            is_para: true,
            name: "DerivedFrom53".to_owned(),
            pap: DocParaProps::default(),
            chp: DocCharProps::default(),
        },
    );

    let mut warnings = WarningCollector::new(8);
    let styles_xml = build_styles_xml(&fmt, &mut warnings).expect("styles xml");
    assert!(styles_xml.contains(r#"w:styleId="2""#));
    assert!(styles_xml.contains(r#"w:styleId="DocStyle53""#));
    assert!(styles_xml.contains(r#"<w:basedOn w:val="DocStyle53"/>"#));

    let style_ids = super::super::build_style_id_map(&fmt.styles);
    let mut p_out = String::new();
    let pp = DocParaProps {
        istd: 53,
        ..Default::default()
    };
    write_ppr_xml(&pp, &style_ids, None, None, &mut p_out);
    assert_eq!(p_out, r#"<w:pPr><w:pStyle w:val="DocStyle53"/></w:pPr>"#);
}
