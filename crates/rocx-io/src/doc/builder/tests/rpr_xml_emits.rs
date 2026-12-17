use super::*;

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
    super::super::write_rpr_xml(&chp, &fmt, &mut rpr_out);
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
    super::super::write_rpr_xml(&chp, &fmt, &mut rpr_out);
    assert_eq!(
        rpr_out,
        r#"<w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="宋体"/></w:rPr>"#
    );

    let settings = super::super::build_settings_xml(DocDocumentProps {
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
    use super::super::{write_ppr_xml_with_bidi, write_rpr_xml, write_sect_pr_xml};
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
    use super::super::{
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
