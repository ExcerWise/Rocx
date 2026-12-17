use super::*;

#[test]
fn secondary_story_hyperlinks_emit_xmlns_r_and_per_part_rels() {
    let mut units = Vec::new();
    let ccp_text = push_hyperlink_story(&mut units, "https://body.example", "BodyLink");

    let ftn_base = units.len() as u32;
    let ftn_len = push_hyperlink_story(&mut units, "https://ftn.example", "FtnLink");
    units.push(0x000D); // trailing note terminator
    let ccp_ftn = (units.len() as u32) - ftn_base;

    let hdr_base = units.len() as u32;
    let odd_hdr_rel_s = 0u32;
    let odd_hdr_len = push_hyperlink_story(&mut units, "https://hdr.example", "HdrLink");
    let odd_ftr_rel_s = odd_hdr_len;
    let odd_ftr_len = push_hyperlink_story(&mut units, "https://ftr.example", "FtrLink");
    let _ = hdr_base;
    let ccp_hdd = odd_hdr_len + odd_ftr_len;

    let cmt_base = units.len() as u32;
    let cmt_len = push_hyperlink_story(&mut units, "https://cmt.example", "CmtLink");
    units.push(0x000D);
    let ccp_atn = (units.len() as u32) - cmt_base;

    let edn_base = units.len() as u32;
    let edn_len = push_hyperlink_story(&mut units, "https://edn.example", "EdnLink");
    units.push(0x000D);
    let ccp_edn = (units.len() as u32) - edn_base;

    let mut table = Vec::new();
    let plcffnd_ref = append_plcf_u32(&mut table, &[0, 1], 2);
    let plcffnd_txt = append_plcf_u32(&mut table, &[0, ftn_len], 0);
    let plcfand_ref = append_plcf_u32(&mut table, &[0, 1], 30);
    let plcfand_txt = append_plcf_u32(&mut table, &[0, cmt_len], 0);
    let plcfend_ref = append_plcf_u32(&mut table, &[0, 1], 2);
    let plcfend_txt = append_plcf_u32(&mut table, &[0, edn_len], 0);

    // Plcfhdd has 13 CPs covering indices 0..12; index 6 = odd header, index 8 = odd footer.
    let mut hdd_cps = vec![0u32; 13];
    hdd_cps[6] = odd_hdr_rel_s;
    hdd_cps[7] = odd_hdr_rel_s + odd_hdr_len;
    hdd_cps[8] = odd_ftr_rel_s;
    for slot in &mut hdd_cps[9..] {
        *slot = odd_ftr_rel_s + odd_ftr_len;
    }
    let plcfhdd = append_plcf_u32(&mut table, &hdd_cps, 0);

    let fib = WordFib {
        is_ww8: true,
        n_fib: 0x00C1,
        table_stream_name: "1Table",
        f_complex: false,
        ww6_fc_min: 0,
        ww6_fc_mac: 0,
        ccp_text,
        ccp_ftn,
        ccp_hdd,
        ccp_atn,
        ccp_edn,
        stsh: FcLcb::default(),
        plcffnd_ref,
        plcffnd_txt,
        plcfand_ref,
        plcfand_txt,
        plcfsed: FcLcb::default(),
        plcfhdd,
        plcfbte_chpx: FcLcb::default(),
        plcfbte_papx: FcLcb::default(),
        sttbf_ffn: FcLcb::default(),
        dop: FcLcb::default(),
        clx: FcLcb::default(),
        plcfend_ref,
        plcfend_txt,
        plf_lst: FcLcb::default(),
        plf_lfo: FcLcb::default(),
    };

    let text = DocTextStream {
        units,
        pieces: Vec::new(),
    };
    let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).expect("empty formatting catalog");
    let meta = DocCoreMetadata::default();
    let limits = ResourceLimits::DEFAULT;
    let cancel = CancellationToken::new();
    let mut warnings = WarningCollector::new(64);
    let pkg = build_ooxml_from_doc(
        &DocBuildInput {
            fib: &fib,
            table: &table,
            data_stream: &[],
            text: &text,
            fmt: &fmt,
            meta: &meta,
            limits: &limits,
            cancel: &cancel,
        },
        &mut warnings,
    )
    .expect("build package with secondary story hyperlinks");

    pkg.validate_invariants().expect("valid OPC invariants");
    for part in [
        "word/document.xml",
        "word/footnotes.xml",
        "word/endnotes.xml",
        "word/comments.xml",
        "word/header1.xml",
        "word/footer1.xml",
    ] {
        assert!(
            pkg.part(&PartId::new(part).expect("valid part id"))
                .is_some(),
            "missing expected part `{part}`"
        );
    }

    let ext = pkg.external_targets();
    for (owner, url) in [
        ("word/document.xml", "https://body.example"),
        ("word/footnotes.xml", "https://ftn.example"),
        ("word/endnotes.xml", "https://edn.example"),
        ("word/comments.xml", "https://cmt.example"),
        ("word/header1.xml", "https://hdr.example"),
        ("word/footer1.xml", "https://ftr.example"),
    ] {
        assert!(
            ext.iter().any(|rec| {
                rec.owner.as_ref().map(PartId::as_str) == Some(owner)
                    && rec.rel_type == REL_TYPE_HYPERLINK
                    && rec.raw_target == url
            }),
            "expected external hyperlink `{url}` owned by `{owner}` in {ext:?}"
        );
    }
}

#[test]
fn sanitizes_forbidden_xml_control_chars_in_styles_numbering_and_rels() {
    use super::super::{
        DocFormattingCatalog, WordFib, build_doc_rels_xml, build_numbering_xml, build_styles_xml,
    };
    use crate::doc::sprm::{DocListLevel, DocStyleEntry};

    let fib = WordFib {
        is_ww8: true,
        n_fib: 0x00C1,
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
    let mut fmt =
        DocFormattingCatalog::parse(&[], &[], &[], &fib).expect("empty formatting catalog");
    fmt.styles.insert(
        20,
        DocStyleEntry {
            istd: 20,
            sti: 0x0FFE,
            based_on: None,
            is_para: true,
            name: "Bad\x0BName\x1F".to_owned(),
            pap: DocParaProps::default(),
            chp: Default::default(),
        },
    );
    fmt.lists.lists.insert(
        7,
        vec![DocListLevel {
            nfc: 0,
            start_at: 1,
            text: "\u{0000}.\x0B\x0C".to_owned(),
            ..DocListLevel::default()
        }],
    );
    fmt.lists.lfo_to_lsid.push(7);

    let mut warnings = WarningCollector::new(32);
    let styles_xml = build_styles_xml(&fmt, &mut warnings).expect("styles XML sanitized");
    assert!(styles_xml.contains("BadName"));
    let num_xml = build_numbering_xml(&fmt, &mut warnings)
        .expect("numbering XML sanitized")
        .expect("numbering present");
    assert!(num_xml.contains("%1.") || num_xml.contains("1."));
    let rels = vec![(
        "rId1".to_owned(),
        REL_TYPE_HYPERLINK.to_owned(),
        "https://example.com/\x0Bbad".to_owned(),
        true,
    )];
    let rels_xml = build_doc_rels_xml(&rels, &mut warnings).expect("rels XML sanitized");
    assert!(rels_xml.contains("https://example.com/bad"));
    let built_warnings = warnings.into_warnings();
    assert_eq!(built_warnings.len(), 3);
    assert!(
        built_warnings
            .iter()
            .all(|w| w.kind == ImportWarningKind::Repair)
    );
}

#[test]
fn write_ppr_xml_emits_tabs_element_for_doc_tab_stops() {
    use super::super::write_ppr_xml;
    use crate::doc::sprm::{DocParaProps, DocTabStop};

    let pp = DocParaProps {
        tab_stops: vec![
            DocTabStop {
                pos_twips: 2880,
                jc: 0,
                leader: 0,
            },
            DocTabStop {
                pos_twips: 8640,
                jc: 2,
                leader: 1,
            },
        ],
        ..DocParaProps::default()
    };
    let mut out = String::new();
    write_ppr_xml(&pp, &BTreeMap::new(), None, None, &mut out);
    assert_eq!(
        out,
        r#"<w:pPr><w:tabs><w:tab w:val="left" w:pos="2880"/><w:tab w:val="right" w:pos="8640" w:leader="dot"/></w:tabs></w:pPr>"#
    );
}

#[test]
fn build_styles_xml_emits_normal_based_on_and_style_ppr_fields() {
    use super::super::{DocFormattingCatalog, build_styles_xml};
    use crate::doc::sprm::{DocParaProps, DocStyleEntry, DocTabStop};

    let fib = WordFib {
        is_ww8: true,
        n_fib: 0x00C1,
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
    let mut fmt =
        DocFormattingCatalog::parse(&[], &[], &[], &fib).expect("empty formatting catalog");
    fmt.styles.insert(
        0,
        DocStyleEntry {
            istd: 0,
            sti: 0,
            based_on: None,
            is_para: true,
            name: "Normal".to_owned(),
            pap: DocParaProps {
                jc: Some(3),
                space_after_twips: Some(160),
                ..DocParaProps::default()
            },
            chp: Default::default(),
        },
    );
    fmt.styles.insert(
        1,
        DocStyleEntry {
            istd: 1,
            sti: 1,
            based_on: Some(0),
            is_para: true,
            name: "Heading 1".to_owned(),
            pap: DocParaProps {
                jc: Some(1),
                left_indent_twips: Some(360),
                tab_stops: vec![DocTabStop {
                    pos_twips: 9000,
                    jc: 2,
                    leader: 1,
                }],
                ..DocParaProps::default()
            },
            chp: Default::default(),
        },
    );
    let mut warnings = WarningCollector::new(16);
    let xml = build_styles_xml(&fmt, &mut warnings).expect("styles xml");
    assert!(xml.contains(
            r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:pPr><w:spacing w:after="160"/><w:jc w:val="both"/></w:pPr></w:style>"#
        ));
    assert!(xml.contains(
            r#"<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="Heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:tabs><w:tab w:val="right" w:pos="9000" w:leader="dot"/></w:tabs><w:ind w:left="360"/><w:jc w:val="center"/><w:outlineLvl w:val="0"/></w:pPr></w:style>"#
        ));
}

#[test]
fn render_table_group_unifies_grid_edges_and_emits_grid_span_for_merged_rows() {
    use super::super::{DocFormattingCatalog, DocInlineItem, DocParagraph, render_table_group};
    use crate::doc::sprm::{DocCharProps, DocParaProps};

    let fib = WordFib {
        is_ww8: true,
        n_fib: 0x00C1,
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
    let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).expect("empty formatting catalog");
    let make_cell = |text: &str| DocParagraph {
        para_props: DocParaProps {
            in_table: true,
            ..DocParaProps::default()
        },
        mark_chp: None,
        runs: vec![DocInlineItem::Text {
            text: text.to_owned(),
            chp: DocCharProps::default(),
        }],
        sect_pr: None,
        ends_cell: true,
    };
    let make_ttp = |edges: Vec<i32>| DocParagraph {
        para_props: DocParaProps {
            in_table: true,
            is_ttp: true,
            table_col_edges_twips: edges,
            ..DocParaProps::default()
        },
        mark_chp: None,
        sect_pr: None,
        runs: Vec::new(),
        ends_cell: false,
    };

    let paras = vec![
        make_cell("HeaderSpan4"),
        make_ttp(vec![0, 6769]),
        make_cell("C0"),
        make_cell("C1"),
        make_cell("C2"),
        make_cell("C3"),
        make_ttp(vec![0, 1276, 2936, 4736, 6769]),
    ];
    let mut out = String::new();
    let mut warnings = WarningCollector::new(16);
    render_table_group(&paras, &BTreeMap::new(), &fmt, &mut out, &mut warnings)
        .expect("unified grid table");
    assert!(out.contains(r#"<w:tblW w:w="6769" w:type="dxa"/>"#));
    assert!(out.contains(
            r#"<w:tblGrid><w:gridCol w:w="1276"/><w:gridCol w:w="1660"/><w:gridCol w:w="1800"/><w:gridCol w:w="2033"/></w:tblGrid>"#
        ));
    assert!(out.contains(r#"<w:gridSpan w:val="4"/>"#));
}

#[test]
fn render_table_group_emits_row_height_vmerge_valign_flags_and_jc() {
    use crate::doc::sprm::{DocCharProps, DocParaProps, DocTableCellProps};

    let fib = WordFib {
        is_ww8: true,
        n_fib: 0x00C1,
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
    let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).expect("empty formatting catalog");
    let make_cell = |text: &str| DocParagraph {
        para_props: DocParaProps {
            in_table: true,
            ..DocParaProps::default()
        },
        mark_chp: None,
        runs: vec![DocInlineItem::Text {
            text: text.to_owned(),
            chp: DocCharProps::default(),
        }],
        sect_pr: None,
        ends_cell: true,
    };
    let paras = vec![
        make_cell("Merged"),
        make_cell("Val"),
        DocParagraph {
            para_props: DocParaProps {
                in_table: true,
                is_ttp: true,
                table_col_edges_twips: vec![1200, 3200, 5200],
                table_row_height_twips: Some(-1440),
                table_cant_split: true,
                table_header: true,
                table_jc: Some(1),
                table_cell_props: vec![
                    DocTableCellProps {
                        vmerge: Some(true),
                        valign: Some(1),
                        ..DocTableCellProps::default()
                    },
                    DocTableCellProps {
                        vmerge: None,
                        valign: Some(2),
                        ..DocTableCellProps::default()
                    },
                ],
                ..DocParaProps::default()
            },
            mark_chp: None,
            sect_pr: None,
            runs: Vec::new(),
            ends_cell: false,
        },
        make_cell(""),
        make_cell("Next"),
        DocParagraph {
            para_props: DocParaProps {
                in_table: true,
                is_ttp: true,
                table_col_edges_twips: vec![0, 3200, 5200],
                table_row_height_twips: Some(2400),
                table_jc: Some(1),
                table_cell_props: vec![
                    DocTableCellProps {
                        vmerge: Some(false),
                        valign: None,
                        ..DocTableCellProps::default()
                    },
                    DocTableCellProps::default(),
                ],
                ..DocParaProps::default()
            },
            mark_chp: None,
            sect_pr: None,
            runs: Vec::new(),
            ends_cell: false,
        },
    ];
    let mut out = String::new();
    let mut warnings = WarningCollector::new(16);
    render_table_group(&paras, &BTreeMap::new(), &fmt, &mut out, &mut warnings)
        .expect("table row/cell props rendered");
    assert!(out.contains(
        r#"<w:tblPr><w:tblW w:w="5200" w:type="dxa"/><w:jc w:val="center"/><w:tblBorders>"#
    ));
    assert!(!out.contains("<w:tblInd"));
    assert!(out.contains(r#"<w:trPr><w:gridBefore w:val="1"/><w:cantSplit/><w:trHeight w:val="1440" w:hRule="exact"/><w:tblHeader/><w:jc w:val="center"/></w:trPr>"#));
    assert!(out.contains(r#"<w:trHeight w:val="2400" w:hRule="atLeast"/>"#));
    assert!(out.contains(r#"<w:vMerge w:val="restart"/><w:vAlign w:val="center"/></w:tcPr>"#));
    assert!(out.contains(r#"<w:vAlign w:val="bottom"/></w:tcPr>"#));
    assert!(out.contains(r#"<w:vMerge/></w:tcPr>"#));
}
