use rocx_contracts::{PartId, ResourceLimits};
use rocx_store::REL_TYPE_HYPERLINK;

use super::*;
use crate::doc::fib::FcLcb;

fn encode_utf16_units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn append_plcf_u32(table: &mut Vec<u8>, cps: &[u32], elem_bytes: usize) -> FcLcb {
    let fc = table.len() as u32;
    for &cp in cps {
        table.extend_from_slice(&cp.to_le_bytes());
    }
    let n_elems = cps.len().saturating_sub(1);
    table.extend(std::iter::repeat_n(0u8, n_elems * elem_bytes));
    FcLcb {
        fc,
        lcb: table.len() as u32 - fc,
    }
}

fn push_hyperlink_story(units: &mut Vec<u16>, url: &str, label: &str) -> u32 {
    let start = units.len() as u32;
    units.push(0x0013);
    units.extend(encode_utf16_units(&format!(r#"HYPERLINK "{url}""#)));
    units.push(0x0014);
    units.extend(encode_utf16_units(label));
    units.push(0x0015);
    units.push(0x000D);
    units.len() as u32 - start
}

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
    use super::{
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
    use super::write_ppr_xml;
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
    use super::{DocFormattingCatalog, build_styles_xml};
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
    use super::{DocFormattingCatalog, DocInlineItem, DocParagraph, render_table_group};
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
    use super::{write_ppr_xml, write_sect_pr_xml};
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
    use super::{DocFormattingCatalog, WordFib, build_numbering_xml};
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
    use super::{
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
    use super::{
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
    let style_ids = super::build_style_id_map(&fmt.styles);
    render_paragraph(&para, &style_ids, &fmt, None, &mut p_out, &mut warnings).unwrap();
    assert_eq!(p_out, r#"<w:p><w:r><w:br w:type="column"/></w:r></w:p>"#);
}

fn make_table_para(text: &str, mut props: DocParaProps, ends_cell: bool) -> DocParagraph {
    props.in_table = true;
    let runs = if text.is_empty() {
        Vec::new()
    } else {
        vec![DocInlineItem::Text {
            text: text.to_string(),
            chp: DocCharProps::default(),
        }]
    };
    DocParagraph {
        para_props: props,
        mark_chp: None,
        ends_cell,
        sect_pr: None,
        runs,
    }
}

fn empty_test_fib() -> WordFib {
    WordFib {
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
    }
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
    let style_ids = super::build_style_id_map(&fmt.styles);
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

    let style_ids = super::build_style_id_map(&fmt.styles);
    let mut p_out = String::new();
    let pp = DocParaProps {
        istd: 53,
        ..Default::default()
    };
    write_ppr_xml(&pp, &style_ids, None, None, &mut p_out);
    assert_eq!(p_out, r#"<w:pPr><w:pStyle w:val="DocStyle53"/></w:pPr>"#);
}

#[test]
fn write_rpr_xml_emits_highlight_after_sz_and_before_underline() {
    let fib = empty_test_fib();
    let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
    let chp = DocCharProps {
        color_hex: Some("112233".to_owned()),
        size_hp: Some(24),
        highlight: Some("yellow"),
        underline: Some(1),
        ..Default::default()
    };
    let mut rpr_out = String::new();
    super::write_rpr_xml(&chp, &fmt, &mut rpr_out);
    assert_eq!(
        rpr_out,
        r#"<w:rPr><w:color w:val="112233"/><w:sz w:val="24"/><w:szCs w:val="24"/><w:highlight w:val="yellow"/><w:u w:val="single"/></w:rPr>"#
    );
}

#[test]
fn emits_doc_defaults_multi_slot_rfonts_and_dop_settings_xml() {
    use crate::doc::sprm::{DocDefaultFonts, DocDocumentProps};

    let fib = empty_test_fib();
    let mut fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
    fmt.fonts = vec![
        "Times New Roman".to_owned(),
        "宋体".to_owned(),
        "Calibri".to_owned(),
        "Tahoma".to_owned(),
    ];
    fmt.default_fonts = DocDefaultFonts {
        ftc_ascii: Some(0),
        ftc_east_asia: Some(1),
        ftc_h_ansi: Some(2),
        ftc_cs: Some(3),
    };
    let mut warnings = WarningCollector::new(8);
    let styles_xml = build_styles_xml(&fmt, &mut warnings).expect("styles xml");
    assert!(styles_xml.contains(
            r#"<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Calibri" w:eastAsia="宋体" w:cs="Tahoma"/></w:rPr></w:rPrDefault></w:docDefaults>"#
        ));

    let chp = DocCharProps {
        ftc_ascii: Some(0),
        ftc_east_asia: Some(1),
        ..Default::default()
    };
    let mut rpr_out = String::new();
    super::write_rpr_xml(&chp, &fmt, &mut rpr_out);
    assert_eq!(
        rpr_out,
        r#"<w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="宋体"/></w:rPr>"#
    );

    let settings = super::build_settings_xml(DocDocumentProps {
        mirror_margins: true,
        default_tab_stop_twips: Some(420),
        no_tab_hang_ind: true,
        space_for_ul: true,
        balance_sbcs_dbcs: true,
        do_not_leave_backslash_alone: false,
        ul_trail_space: true,
        do_not_expand_shift_return: true,
    });
    assert!(settings.contains("<w:mirrorMargins/>"));
    assert!(settings.contains(r#"<w:defaultTabStop w:val="420"/>"#));
    assert!(settings.contains(
            "<w:compat><w:spaceForUL/><w:balanceSingleByteDoubleByteWidth/><w:ulTrailSpace/><w:doNotExpandShiftReturn/><w:noTabHangInd/></w:compat>"
        ));
}

#[test]
fn write_ppr_xml_emits_ilfo_zero_and_explicit_false_keep_break_flags() {
    let style_ids = BTreeMap::new();
    let pp_clear = DocParaProps {
        keep_next: Some(false),
        keep_lines: Some(false),
        page_break_before: Some(false),
        ilfo: Some(0),
        ilvl: Some(3),
        ..Default::default()
    };
    let mut out_clear = String::new();
    write_ppr_xml(&pp_clear, &style_ids, None, None, &mut out_clear);
    assert_eq!(
        out_clear,
        r#"<w:pPr><w:keepNext w:val="0"/><w:keepLines w:val="0"/><w:pageBreakBefore w:val="0"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="0"/></w:numPr></w:pPr>"#
    );

    let pp_set = DocParaProps {
        keep_next: Some(true),
        keep_lines: Some(true),
        page_break_before: Some(true),
        ilfo: Some(2),
        ilvl: Some(3),
        ..Default::default()
    };
    let mut out_set = String::new();
    write_ppr_xml(&pp_set, &style_ids, None, None, &mut out_set);
    assert_eq!(
        out_set,
        r#"<w:pPr><w:keepNext/><w:keepLines/><w:pageBreakBefore/><w:numPr><w:ilvl w:val="3"/><w:numId w:val="2"/></w:numPr></w:pPr>"#
    );

    let mut out_empty = String::new();
    write_ppr_xml(
        &DocParaProps::default(),
        &style_ids,
        None,
        None,
        &mut out_empty,
    );
    assert!(out_empty.is_empty());
}

#[test]
fn write_ppr_xml_emits_schema_ordered_frame_pr_numeric_and_symbolic() {
    use crate::doc::sprm::DocFrameProps;

    let style_ids = BTreeMap::new();
    let pp_num = DocParaProps {
        page_break_before: Some(true),
        ilfo: Some(2),
        ilvl: Some(0),
        frame: DocFrameProps {
            width_twips: Some(1744),
            height_abs_raw: Some(0x86C1), // atLeast 1729
            h_space_twips: Some(180),
            v_space_twips: Some(120),
            wrap: Some(2),  // around
            pc: Some(0x60), // vert=text (2), horz=margin (1)
            dxa_abs: Some(360),
            dya_abs: Some(1),
            lock_anchor: Some(true),
        },
        ..Default::default()
    };
    let mut out_num = String::new();
    write_ppr_xml(&pp_num, &style_ids, None, None, &mut out_num);
    assert_eq!(
        out_num,
        r#"<w:pPr><w:pageBreakBefore/><w:framePr w:w="1744" w:h="1729" w:hRule="atLeast" w:hSpace="180" w:vSpace="120" w:wrap="around" w:vAnchor="text" w:hAnchor="margin" w:x="360" w:y="1" w:anchorLock="1"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr>"#
    );

    for (dx, x_attr, dy, y_attr, h_raw, h_attr, pc, v_a, h_a, wrap_v, w_attr, lock, l_attr) in [
        (
            Some(0),
            r#"w:xAlign="left""#,
            Some(-4),
            r#"w:yAlign="top""#,
            Some(400),
            r#"w:h="400" w:hRule="exact""#,
            Some(0x90),
            "page",
            "page",
            Some(1),
            "notBeside",
            Some(false),
            r#" w:anchorLock="0""#,
        ),
        (
            Some(-4),
            r#"w:xAlign="center""#,
            Some(-8),
            r#"w:yAlign="center""#,
            Some(0),
            r#"w:hRule="auto""#,
            Some(0x00),
            "margin",
            "text",
            Some(3),
            "none",
            None,
            "",
        ),
        (
            Some(-8),
            r#"w:xAlign="right""#,
            Some(-12),
            r#"w:yAlign="bottom""#,
            None,
            "",
            Some(0x20),
            "text",
            "text",
            Some(4),
            "tight",
            None,
            "",
        ),
        (
            Some(-12),
            r#"w:xAlign="inside""#,
            Some(-16),
            r#"w:yAlign="inside""#,
            None,
            "",
            None,
            "text",
            "text",
            Some(5),
            "through",
            None,
            "",
        ),
        (
            Some(-16),
            r#"w:xAlign="outside""#,
            Some(-20),
            r#"w:yAlign="outside""#,
            None,
            "",
            None,
            "text",
            "text",
            Some(0),
            "auto",
            None,
            "",
        ),
    ] {
        let pp = DocParaProps {
            frame: DocFrameProps {
                width_twips: Some(1200),
                height_abs_raw: h_raw,
                h_space_twips: None,
                v_space_twips: None,
                wrap: wrap_v,
                pc,
                dxa_abs: dx,
                dya_abs: dy,
                lock_anchor: lock,
            },
            ..Default::default()
        };
        let mut out = String::new();
        write_ppr_xml(&pp, &style_ids, None, None, &mut out);
        assert!(out.contains(x_attr), "missing {x_attr} in {out}");
        assert!(out.contains(y_attr), "missing {y_attr} in {out}");
        if !h_attr.is_empty() {
            assert!(out.contains(h_attr), "missing {h_attr} in {out}");
        }
        assert!(out.contains(&format!(
            r#"w:wrap="{w_attr}" w:vAnchor="{v_a}" w:hAnchor="{h_a}""#
        )));
        if !l_attr.is_empty() {
            assert!(out.contains(l_attr), "missing {l_attr} in {out}");
        }
    }
}

#[test]
fn render_table_group_emits_schema_ordered_layout_and_cell_margins() {
    use crate::doc::sprm::{DocCellMargins, DocTableCellProps};

    let fib = empty_test_fib();
    let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
    let mut warnings = WarningCollector::new(16);

    // Fixed table (default table_autofit=false), gap_half=0 fallback + partial tblCellMar top/left override,
    // and per-cell tcMar between vMerge and vAlign.
    let fixed_paras = vec![
        make_table_para("A", DocParaProps::default(), true),
        make_table_para("B", DocParaProps::default(), true),
        DocParagraph {
            para_props: DocParaProps {
                in_table: true,
                is_ttp: true,
                table_col_edges_twips: vec![0, 1000, 2000],
                table_col_widths_twips: vec![1000, 1000],
                table_dxa_gap_half: Some(0),
                table_cell_margins: DocCellMargins {
                    top: Some(30),
                    left: Some(15),
                    bottom: None,
                    right: None,
                },
                table_cell_props: vec![
                    DocTableCellProps {
                        vmerge: Some(false),
                        valign: Some(1),
                        margins: DocCellMargins {
                            top: Some(15),
                            left: Some(20),
                            bottom: Some(0),
                            right: Some(25),
                        },
                    },
                    DocTableCellProps::default(),
                ],
                ..DocParaProps::default()
            },
            mark_chp: None,
            ends_cell: false,
            sect_pr: None,
            runs: Vec::new(),
        },
    ];
    let mut out = String::new();
    render_table_group(&fixed_paras, &fmt.styles, &fmt, &mut out, &mut warnings).unwrap();
    assert!(out.contains(
            r#"</w:tblBorders><w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="30" w:type="dxa"/><w:left w:w="15" w:type="dxa"/><w:right w:w="0" w:type="dxa"/></w:tblCellMar></w:tblPr>"#
        ));
    assert!(out.contains(
            r#"<w:vMerge/><w:tcMar><w:top w:w="15" w:type="dxa"/><w:left w:w="20" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="25" w:type="dxa"/></w:tcMar><w:vAlign w:val="center"/></w:tcPr>"#
        ));

    // Autofit enabled omits <w:tblLayout w:type="fixed"/>; negative gap_half does not emit tblCellMar.
    let autofit_paras = vec![
        make_table_para("X", DocParaProps::default(), true),
        DocParagraph {
            para_props: DocParaProps {
                in_table: true,
                is_ttp: true,
                table_col_edges_twips: vec![0, 2000],
                table_col_widths_twips: vec![2000],
                table_autofit: true,
                table_dxa_gap_half: Some(-5),
                ..DocParaProps::default()
            },
            mark_chp: None,
            ends_cell: false,
            sect_pr: None,
            runs: Vec::new(),
        },
    ];
    let mut autofit_out = String::new();
    render_table_group(
        &autofit_paras,
        &fmt.styles,
        &fmt,
        &mut autofit_out,
        &mut warnings,
    )
    .unwrap();
    assert!(!autofit_out.contains("<w:tblLayout"));
    assert!(!autofit_out.contains("<w:tblCellMar"));
    assert!(!autofit_out.contains("<w:tcMar"));
}

#[test]
fn emits_schema_ordered_bidi_rtl_jc_swaps_and_cs_run_props() {
    use super::{write_ppr_xml_with_bidi, write_rpr_xml, write_sect_pr_xml};
    use crate::doc::sprm::{DocCharProps, DocSectionProps, DocTabStop};

    let style_ids = BTreeMap::new();
    // Physical sprmPJc80=2 (right) + bidi=Some(true) swaps to jc="left"; <w:bidi/> sits between <w:tabs> and <w:spacing>.
    let pp_bidi = DocParaProps {
        tab_stops: vec![DocTabStop {
            pos_twips: 1440,
            jc: 0,
            leader: 0,
        }],
        bidi: Some(true),
        space_after_twips: Some(120),
        jc: Some(2),
        jc_is_logical: false,
        ..Default::default()
    };
    let mut out = String::new();
    write_ppr_xml_with_bidi(&pp_bidi, &style_ids, false, None, None, "", &mut out);
    assert_eq!(
        out,
        r#"<w:pPr><w:tabs><w:tab w:val="left" w:pos="1440"/></w:tabs><w:bidi/><w:spacing w:after="120"/><w:jc w:val="left"/></w:pPr>"#
    );

    // Inherited bidi from style with pp.bidi=None swaps physical jc=0 -> jc="right".
    let pp_inh = DocParaProps {
        jc: Some(0),
        jc_is_logical: false,
        ..Default::default()
    };
    let mut out_inh = String::new();
    write_ppr_xml_with_bidi(&pp_inh, &style_ids, true, None, None, "", &mut out_inh);
    assert_eq!(out_inh, r#"<w:pPr><w:jc w:val="right"/></w:pPr>"#);

    // Explicit pp.bidi=Some(false) overrides inherited bidi; logical sprmPJc is never swapped.
    let pp_override = DocParaProps {
        bidi: Some(false),
        jc: Some(2),
        jc_is_logical: false,
        ..Default::default()
    };
    let mut out_ovr = String::new();
    write_ppr_xml_with_bidi(&pp_override, &style_ids, true, None, None, "", &mut out_ovr);
    assert_eq!(
        out_ovr,
        r#"<w:pPr><w:bidi w:val="0"/><w:jc w:val="right"/></w:pPr>"#
    );

    let pp_logical = DocParaProps {
        bidi: Some(true),
        jc: Some(2),
        jc_is_logical: true,
        ..Default::default()
    };
    let mut out_log = String::new();
    write_ppr_xml_with_bidi(&pp_logical, &style_ids, false, None, None, "", &mut out_log);
    assert_eq!(out_log, r#"<w:pPr><w:bidi/><w:jc w:val="right"/></w:pPr>"#);

    // Table bidiVisual sits between tblpPr and tblW; section bidi sits after cols and before </w:sectPr>.
    let fib = empty_test_fib();
    let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
    let mut warnings = WarningCollector::new(8);
    let tbl_paras = vec![
        make_table_para("RtlCell", DocParaProps::default(), true),
        DocParagraph {
            para_props: DocParaProps {
                in_table: true,
                is_ttp: true,
                table_col_edges_twips: vec![0, 2000],
                table_col_widths_twips: vec![2000],
                table_bidi: true,
                ..DocParaProps::default()
            },
            mark_chp: None,
            ends_cell: false,
            sect_pr: None,
            runs: Vec::new(),
        },
    ];
    let mut tbl_out = String::new();
    render_table_group(&tbl_paras, &fmt.styles, &fmt, &mut tbl_out, &mut warnings).unwrap();
    assert!(
        tbl_out.starts_with(r#"<w:tbl><w:tblPr><w:bidiVisual/><w:tblW w:w="2000" w:type="dxa"/>"#)
    );

    let sec = DocSectionProps {
        col_count: 2,
        col_space: 360,
        bidi: true,
        ..DocSectionProps::default()
    };
    let mut sec_out = String::new();
    write_sect_pr_xml(&sec, None, None, &mut sec_out);
    assert!(sec_out.ends_with(r#"<w:cols w:num="2" w:space="360"/><w:bidi/></w:sectPr>"#));

    // Run complex-script & RTL formatting: bCs, iCs, szCs override, standalone szCs, and rtl on/off.
    let chp_cs = DocCharProps {
        bold: Some(false),
        bold_cs: Some(true),
        italic: Some(true),
        italic_cs: Some(false),
        size_hp: Some(20),
        size_cs_hp: Some(28),
        rtl: Some(true),
        ..DocCharProps::default()
    };
    let mut rpr_out = String::new();
    write_rpr_xml(&chp_cs, &fmt, &mut rpr_out);
    assert_eq!(
        rpr_out,
        r#"<w:rPr><w:b w:val="0"/><w:bCs/><w:i/><w:iCs w:val="0"/><w:sz w:val="20"/><w:szCs w:val="28"/><w:rtl/></w:rPr>"#
    );

    let chp_cs_only = DocCharProps {
        size_cs_hp: Some(32),
        rtl: Some(false),
        ..DocCharProps::default()
    };
    let mut rpr_only_out = String::new();
    write_rpr_xml(&chp_cs_only, &fmt, &mut rpr_only_out);
    assert_eq!(
        rpr_only_out,
        r#"<w:rPr><w:szCs w:val="32"/><w:rtl w:val="0"/></w:rPr>"#
    );
}

#[test]
fn emits_paragraph_mark_rpr_in_ct_ppr_order_and_skips_empty_chp() {
    use super::{
        DocFormattingCatalog, DocParagraph, render_paragraph, write_ppr_xml_with_bidi,
        write_rpr_xml,
    };
    use crate::doc::sprm::{DocCharProps, DocParaProps, DocSectionProps};

    let fib = empty_test_fib();
    let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
    let style_ids = BTreeMap::new();

    // 1) write_rpr_xml omits <w:rPr> when only non-emittable fields are present.
    let non_emittable = DocCharProps {
        size_hp: Some(0),
        size_cs_hp: Some(0),
        vert_align: Some(0),
        is_special: true,
        ..DocCharProps::default()
    };
    let mut empty_rpr = String::new();
    write_rpr_xml(&non_emittable, &fmt, &mut empty_rpr);
    assert!(
        empty_rpr.is_empty(),
        "non-emittable chp must produce empty rPr, got {empty_rpr}"
    );

    // write_ppr_xml_with_bidi omits <w:pPr> when mark_rpr_xml is empty and no other fields are set.
    let mut empty_ppr = String::new();
    write_ppr_xml_with_bidi(
        &DocParaProps::default(),
        &style_ids,
        false,
        None,
        None,
        &empty_rpr,
        &mut empty_ppr,
    );
    assert!(
        empty_ppr.is_empty(),
        "empty pPr+rPr must be omitted, got {empty_ppr}"
    );

    // 2) CT_PPr schema order: <w:jc>/<w:outlineLvl> -> <w:rPr> -> <w:sectPr>.
    let pp_ord = DocParaProps {
        jc: Some(1),
        outline_lvl: Some(2),
        ..DocParaProps::default()
    };
    let sec = DocSectionProps::default();
    let mut ord_out = String::new();
    write_ppr_xml_with_bidi(
        &pp_ord,
        &style_ids,
        false,
        Some(&sec),
        None,
        r#"<w:rPr><w:sz w:val="2"/></w:rPr>"#,
        &mut ord_out,
    );
    assert!(ord_out.starts_with(
            r#"<w:pPr><w:jc w:val="center"/><w:outlineLvl w:val="2"/><w:rPr><w:sz w:val="2"/></w:rPr><w:sectPr>"#
        ));

    // 3) Empty DocParagraph with mark_chp emits <w:p><w:pPr><w:rPr><w:sz w:val="2"/><w:szCs w:val="2"/></w:rPr></w:pPr></w:p>.
    let spacer = DocParagraph {
        para_props: DocParaProps::default(),
        mark_chp: Some(DocCharProps {
            size_hp: Some(2),
            ..DocCharProps::default()
        }),
        ends_cell: false,
        sect_pr: None,
        runs: Vec::new(),
    };
    let mut p_out = String::new();
    let mut warnings = WarningCollector::new(8);
    render_paragraph(&spacer, &style_ids, &fmt, None, &mut p_out, &mut warnings).unwrap();
    assert_eq!(
        p_out,
        r#"<w:p><w:pPr><w:rPr><w:sz w:val="2"/><w:szCs w:val="2"/></w:rPr></w:pPr></w:p>"#
    );
}
