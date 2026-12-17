use super::{DocParaProps, DocTabStop, DocTableCellProps, apply_papx_sprms, sprm_operand_len};

#[test]
fn decodes_pchg_tabs_add_delete_and_long_255_operand_length() {
    let mut props = DocParaProps::default();
    // sprmPChgTabs (0xC615): cb=11, cDel=0, cAdd=3 at positions 1440 (left), 4500 (right+dot), 9000 (center)
    let mut grpprl = vec![
        0x15, 0xC6, 11, // opcode + cb
        0,  // cDel
        3,  // cAdd
    ];
    grpprl.extend_from_slice(&1440i16.to_le_bytes());
    grpprl.extend_from_slice(&4500i16.to_le_bytes());
    grpprl.extend_from_slice(&9000i16.to_le_bytes());
    grpprl.push(0x00); // left, no leader
    grpprl.push(0x02 | (1 << 3)); // right, dot leader
    grpprl.push(0x01 | (3 << 3)); // center, underscore leader
    // Follow with sprmPJc (0x2403 = 2) to prove operand framing stayed aligned.
    grpprl.extend_from_slice(&[0x03, 0x24, 2]);
    apply_papx_sprms(&grpprl, &[], 0, &mut props);
    assert_eq!(props.jc, Some(2));
    assert_eq!(
        props.tab_stops,
        vec![
            DocTabStop {
                pos_twips: 1440,
                jc: 0,
                leader: 0
            },
            DocTabStop {
                pos_twips: 4500,
                jc: 2,
                leader: 1
            },
            DocTabStop {
                pos_twips: 9000,
                jc: 1,
                leader: 3
            },
        ]
    );

    // Delete ~4500 with close tolerance 100 via sprmPChgTabs (0xC615, long form cb=255) and add 7200.
    let mut del_grpprl = vec![0x15, 0xC6, 255, 1];
    del_grpprl.extend_from_slice(&4480i16.to_le_bytes());
    del_grpprl.extend_from_slice(&100i16.to_le_bytes());
    del_grpprl.push(1); // cAdd
    del_grpprl.extend_from_slice(&7200i16.to_le_bytes());
    del_grpprl.push(0x03); // decimal
    assert_eq!(sprm_operand_len(0xC615, &del_grpprl[2..]), Some((10, 0)));
    del_grpprl.extend_from_slice(&[0x03, 0x24, 1]);
    apply_papx_sprms(&del_grpprl, &[], 0, &mut props);
    assert_eq!(props.jc, Some(1));
    assert_eq!(
        props.tab_stops,
        vec![
            DocTabStop {
                pos_twips: 1440,
                jc: 0,
                leader: 0
            },
            DocTabStop {
                pos_twips: 7200,
                jc: 3,
                leader: 0
            },
            DocTabStop {
                pos_twips: 9000,
                jc: 1,
                leader: 3
            },
        ]
    );

    // sprmPChgTabsPapx (0xC60D) without close tolerance deletes 1440.
    let mut papx_del = vec![0x0D, 0xC6, 4, 1];
    papx_del.extend_from_slice(&1440i16.to_le_bytes());
    papx_del.push(0); // cAdd
    apply_papx_sprms(&papx_del, &[], 0, &mut props);
    assert_eq!(props.tab_stops.len(), 2);
    assert_eq!(props.tab_stops[0].pos_twips, 7200);
}

#[test]
fn decodes_table_row_height_flags_tdef_tc80_and_huge_papx() {
    let mut props = DocParaProps::default();
    // sprmTDyaRowHeight (0x9407 = -1440 exact), sprmTFCantSplit90 (0x3466 = 1),
    // sprmTTableHeader (0x3404 = 1), sprmTJc90 (0x5400 = 1)
    let mut row_sprms = Vec::new();
    row_sprms.extend_from_slice(&[0x07, 0x94]);
    row_sprms.extend_from_slice(&(-1440i16).to_le_bytes());
    row_sprms.extend_from_slice(&[0x66, 0x34, 1]);
    row_sprms.extend_from_slice(&[0x04, 0x34, 1]);
    row_sprms.extend_from_slice(&[0x00, 0x54, 1, 0]);
    // sprmTDefTable (0xD608): 2 cols at [0, 2000, 5000] + 2 TC80 structs
    let mut tdef_payload = vec![2u8];
    tdef_payload.extend_from_slice(&0i16.to_le_bytes());
    tdef_payload.extend_from_slice(&2000i16.to_le_bytes());
    tdef_payload.extend_from_slice(&5000i16.to_le_bytes());
    // Cell 0: fVertMerge | fVertRestart (0x0060), vertAlign=center (1 << 7 = 0x0080) -> 0x00E0
    let mut tc0 = [0u8; 20];
    tc0[..2].copy_from_slice(&0x00E0u16.to_le_bytes());
    // Cell 1: fVertMerge continue (0x0020), vertAlign=bottom (2 << 7 = 0x0100) -> 0x0120
    let mut tc1 = [0u8; 20];
    tc1[..2].copy_from_slice(&0x0120u16.to_le_bytes());
    tdef_payload.extend_from_slice(&tc0);
    tdef_payload.extend_from_slice(&tc1);
    let tdef_len = u16::try_from(tdef_payload.len() - 1).unwrap();
    row_sprms.extend_from_slice(&[0x08, 0xD6]);
    row_sprms.extend_from_slice(&tdef_len.to_le_bytes());
    row_sprms.extend_from_slice(&tdef_payload);

    // Place row_sprms inside a Data stream via sprmPHugePapx (0x6646) at offset 4,
    // including a cyclic self-reference inside Data to verify depth guard.
    let mut huge_body = row_sprms.clone();
    huge_body.extend_from_slice(&[0x46, 0x66, 4, 0, 0, 0]);
    let mut data_stream = vec![0u8; 4];
    data_stream.extend_from_slice(&u16::try_from(huge_body.len()).unwrap().to_le_bytes());
    data_stream.extend_from_slice(&huge_body);

    let outer = vec![0x46, 0x66, 4, 0, 0, 0];
    apply_papx_sprms(&outer, &data_stream, 0, &mut props);

    assert_eq!(props.table_row_height_twips, Some(-1440));
    assert!(props.table_cant_split);
    assert!(props.table_header);
    assert_eq!(props.table_jc, Some(1));
    assert_eq!(props.table_col_widths_twips, vec![2000, 3000]);
    assert_eq!(
        props.table_cell_props,
        vec![
            DocTableCellProps {
                vmerge: Some(true),
                valign: Some(1),
                ..DocTableCellProps::default()
            },
            DocTableCellProps {
                vmerge: Some(false),
                valign: Some(2),
                ..DocTableCellProps::default()
            },
        ]
    );

    // Extreme i16::MIN height and out-of-bounds HugePapx offset must not panic.
    let mut edge = DocParaProps::default();
    let mut edge_sprms = vec![0x07, 0x94];
    edge_sprms.extend_from_slice(&i16::MIN.to_le_bytes());
    edge_sprms.extend_from_slice(&[0x45, 0x66, 0xFF, 0xFF, 0x00, 0x00]);
    apply_papx_sprms(&edge_sprms, &data_stream, 0, &mut edge);
    assert_eq!(edge.table_row_height_twips, Some(i16::MIN));
}

#[test]
fn decodes_multi_section_plcfsed_with_landscape_and_bkc() {
    use super::{DocSectionProps, parse_sections};

    // Two SEPX records inside WordDocument stream:
    // sepx0 at offset 4: portrait 11906x16838, bkc=2
    let mut word_doc = vec![0u8; 4];
    let sepx0: Vec<u8> = [
        0x09, 0x30, 2, // sprmSBkc = 2
        0x1D, 0x30, 1, // sprmSBOrientation = portrait (dmOrientPortrait = 1)
        0x1F, 0xB0, 0x82, 0x2E, // w = 11906
        0x20, 0xB0, 0xC6, 0x41, // h = 16838
        0x23, 0x90, 0x8A, 0x05, // sprmSDyaTop = 1418
        0x24, 0x90, 0x18, 0x06, // sprmSDyaBottom = 1560
        0x17, 0xB0, 0xC4, 0x02, // sprmSDyaHdrTop = 708
        0x18, 0xB0, 0x2C, 0x01, // sprmSDyaHdrBottom = 300
    ]
    .to_vec();
    word_doc.extend_from_slice(&u16::try_from(sepx0.len()).unwrap().to_le_bytes());
    word_doc.extend_from_slice(&sepx0);

    let sepx1_off = u32::try_from(word_doc.len()).unwrap();
    let mut sepx1: Vec<u8> = [
        0x09, 0x30, 0, // sprmSBkc = 0 (continuous)
        0x1D, 0x30, 2, // sprmSBOrientation = landscape
        0x1F, 0xB0, 0xC6, 0x41, // w = 16838
        0x20, 0xB0, 0x82, 0x2E, // h = 11906
    ]
    .to_vec();
    sepx1.extend_from_slice(&[0x23, 0x90]);
    sepx1.extend_from_slice(&(-720i16).to_le_bytes()); // negative exact top margin
    word_doc.extend_from_slice(&u16::try_from(sepx1.len()).unwrap().to_le_bytes());
    word_doc.extend_from_slice(&sepx1);

    // PlcfSed: 3 CPs (0, 50, 100) + 2 12-byte SED entries
    let mut plcfsed = Vec::new();
    for cp in [0u32, 50, 100] {
        plcfsed.extend_from_slice(&cp.to_le_bytes());
    }
    for fc in [4u32, sepx1_off] {
        let mut sed = [0u8; 12];
        sed[2..6].copy_from_slice(&fc.to_le_bytes());
        plcfsed.extend_from_slice(&sed);
    }

    let sections = parse_sections(&word_doc, &plcfsed);
    assert_eq!(sections.len(), 2);
    assert_eq!(sections[0].end_cp, 50);
    assert_eq!(
        sections[0].props,
        DocSectionProps {
            width_twips: 11_906,
            height_twips: 16_838,
            landscape: false,
            bkc: 2,
            mar_top: 1_418,
            mar_bottom: 1_560,
            mar_header: 708,
            mar_footer: 300,
            ..DocSectionProps::default()
        }
    );
    assert_eq!(sections[1].end_cp, 100);
    assert_eq!(
        sections[1].props,
        DocSectionProps {
            width_twips: 16_838,
            height_twips: 11_906,
            landscape: true,
            bkc: 0,
            mar_top: -720,
            ..DocSectionProps::default()
        }
    );
}

#[test]
fn parses_plf_lst_levels_past_lstf_header_and_decodes_lvl_papx() {
    use super::{DocTabStop, parse_list_tables};
    use crate::doc::fib::{FcLcb, WordFib};

    // Construct a table stream where PlfLst header covers ONLY 2 + 1*28 = 30 bytes,
    // and the single-level LVL record sits immediately after fc + lcb.
    let mut table = vec![0u8; 8];
    let fc_lst = u32::try_from(table.len()).unwrap();
    table.extend_from_slice(&1u16.to_le_bytes()); // cLst = 1
    let mut lstf = [0u8; 28];
    lstf[..4].copy_from_slice(&0x3423_5845u32.to_le_bytes());
    lstf[26..28].copy_from_slice(&0x0001u16.to_le_bytes()); // fSimpleList => 1 level
    table.extend_from_slice(&lstf);
    let lcb_lst = u32::try_from(table.len()).unwrap() - fc_lst;

    // LVL: start=1, nfc=1 (upperRoman), jc=2 (right), ixchFollow=0 (tab), papx + xst
    let lvl_papx: [u8; 17] = [
        0x0F, 0x84, 0x6F, 0x05, // sprmPDxaLeft = 1391
        0x11, 0x84, 0x4C, 0xFF, // sprmPDxaLeft1 = -180
        0x15, 0xC6, 5, 0, 1, 0x6F, 0x05, 0x06, // sprmPChgTabs: pos=1391, jc=6 (num)
        0x00,
    ];
    // Truncate trailing 0x00 so papx is exactly 16 bytes
    let lvl_papx = &lvl_papx[..16];
    let mut lvl = [0u8; 28];
    lvl[..4].copy_from_slice(&1i32.to_le_bytes());
    lvl[4] = 1; // upperRoman
    lvl[5] = 2; // jc = right
    lvl[15] = 0; // tab follow
    lvl[24] = 0; // cbGrpprlChpx
    lvl[25] = u8::try_from(lvl_papx.len()).unwrap();
    table.extend_from_slice(&lvl);
    table.extend_from_slice(lvl_papx);
    // xst: "\u{0000}." (2 UTF-16 code units)
    table.extend_from_slice(&2u16.to_le_bytes());
    table.extend_from_slice(&0u16.to_le_bytes());
    table.extend_from_slice(&(u16::from(b'.')).to_le_bytes());

    // PlfLfo: cLfo = 1 pointing to lsid 0x34235845
    let fc_lfo = u32::try_from(table.len()).unwrap();
    table.extend_from_slice(&1u32.to_le_bytes());
    let mut lfo = [0u8; 16];
    lfo[..4].copy_from_slice(&0x3423_5845u32.to_le_bytes());
    table.extend_from_slice(&lfo);
    let lcb_lfo = u32::try_from(table.len()).unwrap() - fc_lfo;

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
        plf_lst: FcLcb {
            fc: fc_lst,
            lcb: lcb_lst,
        },
        plf_lfo: FcLcb {
            fc: fc_lfo,
            lcb: lcb_lfo,
        },
    };

    let sliced = fib.slice_table_from_header(&table, fib.plf_lst);
    assert!(sliced.is_some());
    let tables = parse_list_tables(sliced, fib.slice_table(&table, fib.plf_lfo), &[]);
    assert_eq!(tables.lfo_to_lsid, vec![0x3423_5845]);
    let lvls = tables.lists.get(&0x3423_5845).expect("decoded list levels");
    assert_eq!(lvls.len(), 1);
    assert_eq!(lvls[0].nfc, 1);
    assert_eq!(lvls[0].jc, 2);
    assert_eq!(lvls[0].ixch_follow, 0);
    assert_eq!(lvls[0].text, "\u{0000}.");
    assert_eq!(lvls[0].pap.left_indent_twips, Some(1391));
    assert_eq!(lvls[0].pap.first_indent_twips, Some(-180));
    assert_eq!(
        lvls[0].pap.tab_stops,
        vec![DocTabStop {
            pos_twips: 1391,
            jc: 6,
            leader: 0,
        }]
    );

    // Edge case: truncated LVL / empty slices do not panic.
    let empty = parse_list_tables(None, None, &[]);
    assert!(empty.lists.is_empty());
    assert!(empty.lfo_to_lsid.is_empty());
    let trunc = parse_list_tables(
        Some(&table[fc_lst as usize..fc_lst as usize + 35]),
        None,
        &[],
    );
    assert!(trunc.lists.is_empty());
}

#[test]
fn decodes_style_inherited_tab_clear_and_floating_table_sprms() {
    use super::{DocParaProps, DocTabStop, DocTableFloatProps, apply_papx_sprms};

    // 0xC60D: cb=6, cDel=2 (4320, 8640), cAdd=0 -> records two jc=5 clear stops.
    let mut clear_grpprl = vec![0x0D, 0xC6, 6, 2];
    clear_grpprl.extend_from_slice(&4320i16.to_le_bytes());
    clear_grpprl.extend_from_slice(&8640i16.to_le_bytes());
    clear_grpprl.push(0); // cAdd = 0

    let mut props = DocParaProps::default();
    apply_papx_sprms(&clear_grpprl, &[], 0, &mut props);
    assert_eq!(
        props.tab_stops,
        vec![
            DocTabStop {
                pos_twips: 4320,
                jc: 5,
                leader: 0,
            },
            DocTabStop {
                pos_twips: 8640,
                jc: 5,
                leader: 0,
            },
        ]
    );

    // Subsequent cAdd at 4320 replaces the clear stop cleanly while preserving 8640 clear.
    let mut add_grpprl = vec![0x0D, 0xC6, 5, 0, 1];
    add_grpprl.extend_from_slice(&4320i16.to_le_bytes());
    add_grpprl.push(0x02); // right
    apply_papx_sprms(&add_grpprl, &[], 0, &mut props);
    assert_eq!(
        props.tab_stops,
        vec![
            DocTabStop {
                pos_twips: 4320,
                jc: 2,
                leader: 0,
            },
            DocTabStop {
                pos_twips: 8640,
                jc: 5,
                leader: 0,
            },
        ]
    );

    // Floating table SPRMs matching 4eb6e7be962c byte sequence plus right/top/bottom padding.
    let mut float_sprms = vec![
        0x0D, 0x36, 0xA0, // sprmTPc = 0xA0
        0x0E, 0x94, 0xF1, 0x1E, // sprmTDxaAbs = 7921
        0x0F, 0x94, 0x8D, 0x17, // sprmTDyaAbs = 6029
        0x10, 0x94, 0xB4, 0x00, // sprmTDxaFromText = 180
    ];
    float_sprms.extend_from_slice(&[0x17, 0x94]);
    float_sprms.extend_from_slice(&60i16.to_le_bytes()); // topFromText
    float_sprms.extend_from_slice(&[0x1E, 0x94]);
    float_sprms.extend_from_slice(&120i16.to_le_bytes()); // rightFromText
    float_sprms.extend_from_slice(&[0x1F, 0x94]);
    float_sprms.extend_from_slice(&90i16.to_le_bytes()); // bottomFromText

    let mut float_props = DocParaProps::default();
    apply_papx_sprms(&float_sprms, &[], 0, &mut float_props);
    assert_eq!(
        float_props.table_float,
        DocTableFloatProps {
            pc: Some(0xA0),
            dxa_abs: Some(7921),
            dya_abs: Some(6029),
            left_from_text: Some(180),
            top_from_text: Some(60),
            right_from_text: Some(120),
            bottom_from_text: Some(90),
        }
    );
    assert!(float_props.table_float.is_floating());
    assert!(!DocTableFloatProps::default().is_floating());
}

#[test]
fn decodes_sepx_column_count_spacing_and_separator_with_clamps() {
    use super::{DocSectionProps, decode_sepx_at};

    let make_doc = |grpprl: &[u8]| -> Vec<u8> {
        let mut buf = vec![0u8; 4];
        buf.extend_from_slice(&u16::try_from(grpprl.len()).unwrap().to_le_bytes());
        buf.extend_from_slice(grpprl);
        buf
    };

    // 0x500B=1 (2 cols), 0x900C=425 twips, 0x3019=1 (col_sep=true)
    let mut s2 = DocSectionProps::default();
    let d2 = make_doc(&[0x0B, 0x50, 1, 0, 0x0C, 0x90, 0xA9, 0x01, 0x19, 0x30, 1]);
    decode_sepx_at(&d2, 4, &mut s2);
    assert_eq!(s2.col_count, 2);
    assert_eq!(s2.col_space, 425);
    assert!(s2.col_sep);

    // Edge cases: 0x500B=2 -> 3 cols; negative & >44 clamp cleanly; negative space clamps to 0.
    let mut s_clamp = DocSectionProps::default();
    let mut clamp_bytes = vec![0x0B, 0x50];
    clamp_bytes.extend_from_slice(&(-5i16).to_le_bytes());
    clamp_bytes.extend_from_slice(&[0x0C, 0x90]);
    clamp_bytes.extend_from_slice(&(-120i16).to_le_bytes());
    decode_sepx_at(&make_doc(&clamp_bytes), 4, &mut s_clamp);
    assert_eq!(s_clamp.col_count, 1);
    assert_eq!(s_clamp.col_space, 0);

    let mut s_max = DocSectionProps::default();
    let d_max = make_doc(&[0x0B, 0x50, 100, 0, 0x0B, 0x50, 2, 0]);
    decode_sepx_at(&d_max, 4, &mut s_max);
    assert_eq!(s_max.col_count, 3);
    let mut s_over = DocSectionProps::default();
    decode_sepx_at(&make_doc(&[0x0B, 0x50, 99, 0]), 4, &mut s_over);
    assert_eq!(s_over.col_count, 45);
}

#[test]
fn decodes_nested_table_sprms_itap_inner_cell_and_inner_ttp() {
    let mut grpprl = Vec::new();
    // sprmPFInTable (0x2416) = 1
    grpprl.extend_from_slice(&[0x16, 0x24, 1]);
    // sprmPItap (0x6649) = 2
    grpprl.extend_from_slice(&[0x49, 0x66, 2, 0, 0, 0]);
    // sprmPFInnerTableCell (0x244B) = 1
    grpprl.extend_from_slice(&[0x4B, 0x24, 1]);
    // sprmPFInnerTtp (0x244C) = 1
    grpprl.extend_from_slice(&[0x4C, 0x24, 1]);

    let mut props = DocParaProps::default();
    apply_papx_sprms(&grpprl, &[], 0, &mut props);
    assert!(props.in_table);
    assert_eq!(props.itap, 2);
    assert!(props.is_inner_table_cell);
    assert!(props.is_inner_ttp);
}

#[test]
fn parses_standard_and_extended_font_table_plus_multi_slot_chp_fonts() {
    use super::{DocCharProps, apply_chpx_sprms, parse_font_table};

    let make_ffn = |name: &str| -> Vec<u8> {
        let mut rec = vec![0u8; 39];
        for ch in name.encode_utf16() {
            rec.extend_from_slice(&ch.to_le_bytes());
        }
        rec.extend_from_slice(&0u16.to_le_bytes());
        let mut out = vec![u8::try_from(rec.len()).unwrap()];
        out.extend_from_slice(&rec);
        out
    };

    // Standard non-extended SttbfFfn (cData=2 at off 0, cbExtra=0 at off 2)
    let mut std_ffn = Vec::new();
    std_ffn.extend_from_slice(&2u16.to_le_bytes());
    std_ffn.extend_from_slice(&0u16.to_le_bytes());
    std_ffn.extend_from_slice(&make_ffn("Times New Roman"));
    std_ffn.extend_from_slice(&make_ffn("宋体"));
    assert_eq!(parse_font_table(&std_ffn), vec!["Times New Roman", "宋体"]);

    // Extended SttbfFfn (0xFFFF marker, cData=1 at off 2, cbExtra=0 at off 4)
    let mut ext_ffn = Vec::new();
    ext_ffn.extend_from_slice(&0xFFFFu16.to_le_bytes());
    ext_ffn.extend_from_slice(&1u16.to_le_bytes());
    ext_ffn.extend_from_slice(&0u16.to_le_bytes());
    ext_ffn.extend_from_slice(&make_ffn("Arial"));
    assert_eq!(parse_font_table(&ext_ffn), vec!["Arial"]);

    let mut chp = DocCharProps::default();
    let sprms = [
        0x4F, 0x4A, 0, 0, // ascii = 0
        0x50, 0x4A, 1, 0, // eastAsia = 1
        0x51, 0x4A, 2, 0, // hAnsi = 2
        0x5E, 0x4A, 3, 0, // cs = 3
    ];
    apply_chpx_sprms(&sprms, &mut chp);
    assert_eq!(chp.ftc_ascii, Some(0));
    assert_eq!(chp.ftc_east_asia, Some(1));
    assert_eq!(chp.ftc_h_ansi, Some(2));
    assert_eq!(chp.ftc_cs, Some(3));
}

#[test]
fn parses_stshi_default_fonts_and_dop_compat_settings() {
    use super::{DocDefaultFonts, DocDocumentProps, parse_dop, parse_stsh};

    // STSHI with cb_stshi=20 and rgftcStandardChpStsh = (0, 5, 2, 1)
    let mut stsh = Vec::new();
    stsh.extend_from_slice(&20u16.to_le_bytes());
    let mut stshi = vec![0u8; 20];
    stshi[0..2].copy_from_slice(&0u16.to_le_bytes()); // cstd = 0
    stshi[2..4].copy_from_slice(&10u16.to_le_bytes()); // cbSTDBaseInFile
    stshi[12..14].copy_from_slice(&0u16.to_le_bytes()); // ftcAsci
    stshi[14..16].copy_from_slice(&5u16.to_le_bytes()); // ftcFE
    stshi[16..18].copy_from_slice(&2u16.to_le_bytes()); // ftcOther
    stshi[18..20].copy_from_slice(&1u16.to_le_bytes()); // ftcBi
    stsh.extend_from_slice(&stshi);
    let (styles, defaults) = parse_stsh(&stsh).expect("stsh");
    assert!(styles.is_empty());
    assert_eq!(
        defaults,
        DocDefaultFonts {
            ftc_ascii: Some(0),
            ftc_east_asia: Some(5),
            ftc_h_ansi: Some(2),
            ftc_cs: Some(1),
        }
    );

    // DOP >= 88 bytes: mirrorMargins=true, dxaTab=420, Copts80=0x00000000 (all legacy flags active except noTabHangInd)
    let mut dop = vec![0u8; 92];
    dop[0..2].copy_from_slice(&0x0001u16.to_le_bytes());
    dop[10..12].copy_from_slice(&420u16.to_le_bytes());
    assert_eq!(
        parse_dop(&dop),
        DocDocumentProps {
            mirror_margins: true,
            default_tab_stop_twips: Some(420),
            no_tab_hang_ind: false,
            space_for_ul: true,
            balance_sbcs_dbcs: true,
            do_not_leave_backslash_alone: true,
            ul_trail_space: true,
            do_not_expand_shift_return: true,
        }
    );

    // When Copts80 sets 0xF001 + hi 0x0010, those flags are disabled/enabled per MS-DOC
    dop[84..86].copy_from_slice(&0xF001u16.to_le_bytes());
    dop[86..88].copy_from_slice(&0x0010u16.to_le_bytes());
    assert_eq!(
        parse_dop(&dop),
        DocDocumentProps {
            mirror_margins: true,
            default_tab_stop_twips: Some(420),
            no_tab_hang_ind: true,
            space_for_ul: false,
            balance_sbcs_dbcs: false,
            do_not_leave_backslash_alone: false,
            ul_trail_space: false,
            do_not_expand_shift_return: false,
        }
    );
}

#[test]
fn decodes_ilfo_zero_and_tristate_keep_break_sprms() {
    use super::{DocParaProps, apply_papx_sprms};

    let mut props = DocParaProps::default();
    // sprmPKeep=0 (0x2405), sprmPKeepFollow=0 (0x2406), sprmPPageBreakBefore=1 (0x2407), sprmPIlfo=0 (0x460B)
    let grpprl = [
        0x05, 0x24, 0, // keep_lines = Some(false)
        0x06, 0x24, 0, // keep_next = Some(false)
        0x07, 0x24, 1, // page_break_before = Some(true)
        0x0B, 0x46, 0, 0, // ilfo = Some(0)
    ];
    apply_papx_sprms(&grpprl, &[], 0, &mut props);
    assert_eq!(props.keep_lines, Some(false));
    assert_eq!(props.keep_next, Some(false));
    assert_eq!(props.page_break_before, Some(true));
    assert_eq!(props.ilfo, Some(0));

    let empty = DocParaProps::default();
    assert_eq!(empty.keep_lines, None);
    assert_eq!(empty.keep_next, None);
    assert_eq!(empty.page_break_before, None);
    assert_eq!(empty.ilfo, None);
}

#[test]
fn decodes_frame_pr_sprms_and_partial_pc_axes() {
    use super::{DocFrameProps, DocParaProps, apply_papx_sprms};

    // wrap + hSpace alone do not activate a frame until dimensions/position/pc appear.
    let mut inactive = DocParaProps::default();
    let inert = [
        0x23, 0x24, 2, // sprmPWr = 2 (around)
        0x2F, 0x84, 0xB4, 0x00, // sprmPDxaFromText = 180
    ];
    apply_papx_sprms(&inert, &[], 0, &mut inactive);
    assert!(!inactive.frame.is_active());

    let mut props = DocParaProps::default();
    let grpprl = [
        0x1A, 0x84, 0xD0, 0x06, // sprmPDxaWidth = 1744
        0x2B, 0x44, 0xC1, 0x86, // sprmPWHeightAbs = 0x86C1 (fMinHeight + 1729)
        0x1B, 0x26, 0x60, // sprmPPc = 0x60 (pcVert=2 text, pcHorz=1 margin)
        0x1B, 0x26, 0xF0, // sprmPPc: pcVert=3 & pcHorz=3 preserve both axes (stays 0x60)
        0x18, 0x84, 0xFC, 0xFF, // sprmPDxaAbs = -4 (center)
        0x19, 0x84, 0xF8, 0xFF, // sprmPDyaAbs = -8 (center)
        0x2E, 0x84, 0x78, 0x00, // sprmPDyaFromText = 120
        0x2F, 0x84, 0xB4, 0x00, // sprmPDxaFromText = 180
        0x23, 0x24, 1, // sprmPWr = 1 (notBeside)
        0x30, 0x24, 1, // sprmPFLockAnchor = true
    ];
    apply_papx_sprms(&grpprl, &[], 0, &mut props);
    assert_eq!(
        props.frame,
        DocFrameProps {
            width_twips: Some(1744),
            height_abs_raw: Some(0x86C1),
            h_space_twips: Some(180),
            v_space_twips: Some(120),
            wrap: Some(1),
            pc: Some(0x60),
            dxa_abs: Some(-4),
            dya_abs: Some(-8),
            lock_anchor: Some(true),
        }
    );
    assert!(props.frame.is_active());

    // Partial axis update: pcVert=0 (margin), pcHorz=3 (preserve prior margin 0x40 -> 0x40)
    apply_papx_sprms(&[0x1B, 0x26, 0xC0], &[], 0, &mut props);
    assert_eq!(props.frame.pc, Some(0x40));
}

#[test]
fn decodes_table_layout_and_cell_margin_sprms() {
    use super::{DocCellMargins, DocParaProps, apply_papx_sprms};

    let mut props = DocParaProps::default();
    assert!(!props.table_autofit);
    assert_eq!(props.table_dxa_gap_half, None);
    assert!(props.table_cell_margins.is_empty());

    // 0xD632 before 0xD608 should survive decode_table_def resizing/updating TC80 fields.
    let mut grpprl = vec![
        0x15, 0x36, 1, // sprmTFAutofit = true
        0x02, 0x96, 0x46, 0x00, // sprmTDxaGapHalf = 70
        0x34, 0xD6, 6, 0, 1, 0x05, 3, 20, 0, // sprmTCellPaddingDefault top+bottom = 20 dxa
        0x34, 0xD6, 6, 0, 1, 0x0A, 0, 99,
        0, // sprmTCellPaddingDefault left+right = ftsNil (0)
        0x34, 0xD6, 6, 0, 1, 0x0F, 1, 50, 0, // ftsPercent ignored
        0x34, 0xD6, 3, 0, 1, 0x0F, // short operand ignored
        0x32, 0xD6, 6, 1, 3, 0x03, 3, 15,
        0, // sprmTCellPadding cells [1..3] top+left = 15 dxa
        0x32, 0xD6, 6, 2, 2, 0x0F, 3, 99, 0, // invalid first >= lim ignored
    ];
    // Append 0xD608 (sprmTDefTable) for 3 columns: edges [0, 1000, 2000, 3000], TC80 grf[1] bottom valign (0x0100)
    grpprl.extend_from_slice(&[0x08, 0xD6]);
    let def_payload_len: u16 = (1 + 4 * 2 + 3 * 20) as u16; // 69; sprmTDefTable stores payload_len + 1 (hdr=2, total_op=cb+1)
    grpprl.extend_from_slice(&(def_payload_len + 1).to_le_bytes());
    grpprl.push(3); // itcMac = 3
    for edge in [0i16, 1000, 2000, 3000] {
        grpprl.extend_from_slice(&edge.to_le_bytes());
    }
    // TC80 cell 0: default (0)
    grpprl.extend_from_slice(&[0u8; 20]);
    // TC80 cell 1: valign=2 (bottom -> (2 << 7) = 0x0100), vmerge restart (0x0060)
    let mut tc1 = [0u8; 20];
    tc1[0..2].copy_from_slice(&0x0160u16.to_le_bytes());
    grpprl.extend_from_slice(&tc1);
    // TC80 cell 2: default
    grpprl.extend_from_slice(&[0u8; 20]);
    // 0xD632 after 0xD608 setting cell 0..1 right margin = 0 via ftsNil, plus negative gapHalf
    grpprl.extend_from_slice(&[
        0x32, 0xD6, 6, 0, 1, 0x08, 0, 42, 0, // cell 0 right = 0
        0x02, 0x96, 0xF6, 0xFF, // sprmTDxaGapHalf = -10
        0x15, 0x36, 0, // sprmTFAutofit = false
    ]);

    apply_papx_sprms(&grpprl, &[], 0, &mut props);
    assert!(!props.table_autofit);
    assert_eq!(props.table_dxa_gap_half, Some(-10));
    assert_eq!(
        props.table_cell_margins,
        DocCellMargins {
            top: Some(20),
            left: Some(0),
            bottom: Some(20),
            right: Some(0),
        }
    );
    assert_eq!(props.table_cell_props.len(), 3);
    assert_eq!(
        props.table_cell_props[0].margins,
        DocCellMargins {
            right: Some(0),
            ..DocCellMargins::default()
        }
    );
    assert_eq!(props.table_cell_props[1].vmerge, Some(true));
    assert_eq!(props.table_cell_props[1].valign, Some(2));
    assert_eq!(
        props.table_cell_props[1].margins,
        DocCellMargins {
            top: Some(15),
            left: Some(15),
            bottom: None,
            right: None,
        }
    );
    assert_eq!(
        props.table_cell_props[2].margins,
        DocCellMargins {
            top: Some(15),
            left: Some(15),
            bottom: None,
            right: None,
        }
    );
}

#[test]
fn decodes_bidi_rtl_complex_script_and_jc_precedence_sprms() {
    use super::{DocCharProps, DocSectionProps, apply_chpx_sprms, decode_sepx_at};

    let mut p1 = DocParaProps::default();
    // sprmPJc80=2 (physical right), sprmPFBiDi=1, sprmTFBiDi=1
    apply_papx_sprms(
        &[0x03, 0x24, 2, 0x41, 0x24, 1, 0x0B, 0x56, 1, 0],
        &[],
        0,
        &mut p1,
    );
    assert_eq!(p1.jc, Some(2));
    assert!(!p1.jc_is_logical);
    assert_eq!(p1.bidi, Some(true));
    assert!(p1.table_bidi);

    // sprmPFBiDi=0, sprmTFBiDi=0, sprmPJc=0 (logical left) followed by sprmPJc80=2 must NOT overwrite logical jc!
    apply_papx_sprms(
        &[
            0x41, 0x24, 0, // bidi = Some(false)
            0x0B, 0x56, 0, 0, // table_bidi = false
            0x61, 0x24, 0, // sprmPJc = 0 (logical)
            0x03, 0x24, 2, // sprmPJc80 = 2 (ignored once jc_is_logical)
        ],
        &[],
        0,
        &mut p1,
    );
    assert_eq!(p1.jc, Some(0));
    assert!(p1.jc_is_logical);
    assert_eq!(p1.bidi, Some(false));
    assert!(!p1.table_bidi);

    // Complex-script & RTL CHPX SPRMs
    let mut chp = DocCharProps::default();
    apply_chpx_sprms(
        &[
            0x5A, 0x08, 1, // sprmCFBiDi = true
            0x5C, 0x08, 1, // sprmCFBoldBi = true
            0x5D, 0x08, 0, // sprmCFItalicBi = false
            0x61, 0x4A, 32, 0, // sprmCHpsBi = 32 (16pt)
        ],
        &mut chp,
    );
    assert_eq!(chp.rtl, Some(true));
    assert_eq!(chp.bold_cs, Some(true));
    assert_eq!(chp.italic_cs, Some(false));
    assert_eq!(chp.size_cs_hp, Some(32));

    // Section BiDi: sprmSFBiDi (0x3228 = 1)
    let mut word_doc = vec![0u8; 2];
    let sepx = [0x28, 0x32, 1];
    word_doc.extend_from_slice(&u16::try_from(sepx.len()).unwrap().to_le_bytes());
    word_doc.extend_from_slice(&sepx);
    let mut sec = DocSectionProps::default();
    decode_sepx_at(&word_doc, 2, &mut sec);
    assert!(sec.bidi);
}
