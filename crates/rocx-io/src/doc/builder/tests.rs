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

mod builds_multi_section;
mod rpr_xml_emits;
mod secondary_story_hyperlinks;
