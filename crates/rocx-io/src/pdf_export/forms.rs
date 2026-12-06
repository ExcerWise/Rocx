//! Pure-Rust ISO 32000-1 §7.5.6 incremental PDF `/AcroForm` and `/Widget` emitter.
//!
//! Only touches emitted PDF bytes when at least one exportable form content control exists in the
//! [`DocumentLayout`], guaranteeing a zero-byte difference on non-form PDFs.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::Arc;

use hayro_syntax::Pdf;
use hayro_syntax::object::{Array, Dict, FromBytes as _};
use rocx_contracts::PartId;
use rocx_layout::{BlockBox, DocumentLayout, PageLayout, SdtControlBox};
use rocx_store::ContentControlLock;

use crate::error::IoError;

const MAX_TABLE_WALK_DEPTH: usize = 32;
const MAX_PDF_SCAN_DEPTH: usize = 32;

#[derive(Debug, Clone)]
enum WidgetKind {
    Text {
        value: String,
        multiline: bool,
    },
    Checkbox {
        checked: bool,
    },
    Choice {
        items: Vec<(String, String)>,
        value: String,
        combo_editable: bool,
    },
}

#[derive(Debug, Clone)]
struct PdfFormWidget {
    page_index: usize,
    node_id: u64,
    doc_order: usize,
    tab_index: Option<u32>,
    field_name: String,
    tooltip: Option<String>,
    read_only: bool,
    rect: kurbo::Rect,
    kind: WidgetKind,
}

/// Returns `true` when `layout` contains at least one exportable interactive form widget.
pub(crate) fn has_form_widgets(layout: &DocumentLayout) -> bool {
    !collect_form_widgets(layout).is_empty()
}

/// Appends an ISO 32000-1 §7.5.6 incremental `/AcroForm` update onto a `krilla`-emitted PDF when
/// `layout` contains at least one interactive form widget; returns `pdf_bytes` unchanged otherwise.
pub fn append_acroform_incremental(
    pdf_bytes: &[u8],
    layout: &DocumentLayout,
) -> Result<Vec<u8>, IoError> {
    let widgets = collect_form_widgets(layout);
    if widgets.is_empty() {
        return Ok(pdf_bytes.to_vec());
    }

    let trailer_meta = parse_last_trailer_meta(pdf_bytes)?;
    let pdf_arc = Arc::new(pdf_bytes.to_vec());
    let parsed = Pdf::new(Arc::clone(&pdf_arc)).map_err(|err| {
        IoError::PdfExport(format!("failed to parse base PDF for forms: {err:?}"))
    })?;

    let root_id = parsed.xref().root_id();
    let catalog: Dict<'_> = parsed
        .xref()
        .get(root_id)
        .ok_or_else(|| IoError::PdfExport("missing Catalog in base PDF".to_owned()))?;
    let pages = parsed.pages();
    if pages.len() != layout.pages.len() {
        return Err(IoError::PdfExport(format!(
            "PDF page count {} disagrees with layout page count {}",
            pages.len(),
            layout.pages.len()
        )));
    }

    let mut out = pdf_bytes.to_vec();
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }

    let mut xref_offsets: BTreeMap<u32, (i32, usize)> = BTreeMap::new();
    let mut next_id = trailer_meta.size.max(root_id.obj_number + 1);
    for page in pages.iter() {
        if let Some(pid) = page.raw().obj_id() {
            next_id = next_id.max(pid.obj_number + 1);
        }
    }

    let helv_id = alloc_obj(&mut next_id);
    write_indirect_obj(
        &mut out,
        helv_id,
        0,
        "<< /Type /Font /Subtype /Type1 /Name /Helv /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
        &mut xref_offsets,
    );
    let zadb_id = alloc_obj(&mut next_id);
    write_indirect_obj(
        &mut out,
        zadb_id,
        0,
        "<< /Type /Font /Subtype /Type1 /Name /ZaDb /BaseFont /ZapfDingbats >>",
        &mut xref_offsets,
    );

    let mut widget_ids = vec![0u32; widgets.len()];
    let mut page_widget_ids: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
    for (idx, widget) in widgets.iter().enumerate() {
        let page = &pages[widget.page_index];
        let page_obj_id = page
            .raw()
            .obj_id()
            .ok_or_else(|| IoError::PdfExport("page dictionary missing object id".to_owned()))?;
        let page_h = layout.pages[widget.page_index].height_pt;
        let pdf_rect = to_pdf_rect(widget.rect, page_h);

        let ap_ids = if matches!(widget.kind, WidgetKind::Checkbox { .. }) {
            let (yes_id, off_id) = write_checkbox_appearances(
                &mut out,
                &mut next_id,
                pdf_rect.2 - pdf_rect.0,
                pdf_rect.3 - pdf_rect.1,
                &mut xref_offsets,
            );
            Some((yes_id, off_id))
        } else {
            None
        };

        let wid = alloc_obj(&mut next_id);
        let dict_body = format_widget_dict(widget, pdf_rect, page_obj_id.obj_number, ap_ids);
        write_indirect_obj(&mut out, wid, 0, &dict_body, &mut xref_offsets);
        widget_ids[idx] = wid;
        page_widget_ids
            .entry(widget.page_index)
            .or_default()
            .push(wid);
    }

    let mut tab_order: Vec<usize> = (0..widgets.len()).collect();
    tab_order.sort_by_key(|&i| {
        (
            widgets[i].tab_index.unwrap_or(u32::MAX),
            widgets[i].page_index,
            widgets[i].doc_order,
        )
    });
    let mut fields_str = String::new();
    for (pos, &idx) in tab_order.iter().enumerate() {
        if pos > 0 {
            fields_str.push(' ');
        }
        let _ = write!(fields_str, "{} 0 R", widget_ids[idx]);
    }

    let acroform_id = alloc_obj(&mut next_id);
    let acroform_body = format!(
        "<< /Fields [ {fields_str} ] /NeedAppearances true /DR << /Font << /Helv {helv_id} 0 R /ZaDb {zadb_id} 0 R >> >> /DA (/Helv 10 Tf 0 g) >>"
    );
    write_indirect_obj(&mut out, acroform_id, 0, &acroform_body, &mut xref_offsets);

    // Update /Catalog preserving all existing keys except any stale /AcroForm.
    let updated_catalog = rebuild_dict_replacing(
        &catalog,
        b"AcroForm",
        &format!("/AcroForm {acroform_id} 0 R"),
    )?;
    write_indirect_obj(
        &mut out,
        root_id.obj_number,
        root_id.gen_number,
        &updated_catalog,
        &mut xref_offsets,
    );

    // Update each affected /Page dictionary with merged /Annots.
    for (page_idx, added_ids) in page_widget_ids {
        let page_dict = pages[page_idx].raw();
        let pid = page_dict
            .obj_id()
            .ok_or_else(|| IoError::PdfExport("page dictionary missing object id".to_owned()))?;
        let mut annots_inner = page_dict
            .get::<Array<'_>>(b"Annots")
            .map(|a| String::from_utf8_lossy(a.data()).trim().to_owned())
            .unwrap_or_default();
        for wid in added_ids {
            if !annots_inner.is_empty() {
                annots_inner.push(' ');
            }
            let _ = write!(annots_inner, "{wid} 0 R");
        }
        let updated_page =
            rebuild_dict_replacing(page_dict, b"Annots", &format!("/Annots [ {annots_inner} ]"))?;
        write_indirect_obj(
            &mut out,
            pid.obj_number,
            pid.gen_number,
            &updated_page,
            &mut xref_offsets,
        );
    }

    let xref_offset = out.len();
    write_incremental_xref(&mut out, &xref_offsets);
    let new_size = trailer_meta.size.max(next_id);
    let info_part = trailer_meta
        .info_ref
        .as_deref()
        .map_or(String::new(), |r| format!(" /Info {r}"));
    let trailer = format!(
        "trailer\n<< /Size {new_size} /Root {} {} R /Prev {}{info_part} >>\nstartxref\n{xref_offset}\n%%EOF\n",
        root_id.obj_number, root_id.gen_number, trailer_meta.startxref
    );
    out.extend_from_slice(trailer.as_bytes());
    Ok(out)
}

fn alloc_obj(next_id: &mut u32) -> u32 {
    let id = *next_id;
    *next_id = next_id.saturating_add(1);
    id
}

fn write_indirect_obj(
    out: &mut Vec<u8>,
    obj_num: u32,
    gen_num: i32,
    body: &str,
    xref: &mut BTreeMap<u32, (i32, usize)>,
) {
    let offset = out.len();
    xref.insert(obj_num, (gen_num, offset));
    let text = format!("{obj_num} {gen_num} obj\n{body}\nendobj\n");
    out.extend_from_slice(text.as_bytes());
}

fn write_checkbox_appearances(
    out: &mut Vec<u8>,
    next_id: &mut u32,
    w: f64,
    h: f64,
    xref: &mut BTreeMap<u32, (i32, usize)>,
) -> (u32, u32) {
    let w = w.max(8.0);
    let h = h.max(8.0);
    let yes_stream = format!(
        "q 0.96 g 0 0 {w:.3} {h:.3} re f 0.35 G 0.8 w 0.4 0.4 {bw:.3} {bh:.3} re S 0.1 0.1 0.1 RG 1.4 w {x1:.3} {y1:.3} m {x2:.3} {y2:.3} l {x3:.3} {y3:.3} l S Q",
        bw = (w - 0.8).max(2.0),
        bh = (h - 0.8).max(2.0),
        x1 = w * 0.2,
        y1 = h * 0.5,
        x2 = w * 0.42,
        y2 = h * 0.24,
        x3 = w * 0.82,
        y3 = h * 0.78,
    );
    let off_stream = format!(
        "q 0.96 g 0 0 {w:.3} {h:.3} re f 0.35 G 0.8 w 0.4 0.4 {bw:.3} {bh:.3} re S Q",
        bw = (w - 0.8).max(2.0),
        bh = (h - 0.8).max(2.0),
    );
    let yes_id = alloc_obj(next_id);
    let yes_body = format!(
        "<< /Type /XObject /Subtype /Form /BBox [ 0 0 {w:.3} {h:.3} ] /Length {} >>\nstream\n{yes_stream}\nendstream",
        yes_stream.len()
    );
    write_indirect_obj(out, yes_id, 0, &yes_body, xref);

    let off_id = alloc_obj(next_id);
    let off_body = format!(
        "<< /Type /XObject /Subtype /Form /BBox [ 0 0 {w:.3} {h:.3} ] /Length {} >>\nstream\n{off_stream}\nendstream",
        off_stream.len()
    );
    write_indirect_obj(out, off_id, 0, &off_body, xref);
    (yes_id, off_id)
}

fn format_widget_dict(
    widget: &PdfFormWidget,
    rect: (f64, f64, f64, f64),
    page_obj_num: u32,
    checkbox_aps: Option<(u32, u32)>,
) -> String {
    let mut dict = format!(
        "<< /Type /Annot /Subtype /Widget /Rect [ {:.3} {:.3} {:.3} {:.3} ] /F 4 /P {page_obj_num} 0 R /T {}",
        rect.0,
        rect.1,
        rect.2,
        rect.3,
        encode_pdf_text_string(&widget.field_name)
    );
    if let Some(tip) = widget.tooltip.as_deref()
        && !tip.is_empty()
    {
        let _ = write!(dict, " /TU {}", encode_pdf_text_string(tip));
    }
    let ro_bit: u32 = u32::from(widget.read_only);
    match &widget.kind {
        WidgetKind::Text { value, multiline } => {
            let ff = ro_bit | if *multiline { 1 << 12 } else { 0 };
            let _ = write!(
                dict,
                " /FT /Tx /Ff {ff} /V {} /DA (/Helv 10 Tf 0 g)",
                encode_pdf_text_string(value)
            );
        }
        WidgetKind::Checkbox { checked } => {
            let state = if *checked { "Yes" } else { "Off" };
            let _ = write!(dict, " /FT /Btn /Ff {ro_bit} /V /{state} /AS /{state}");
            if let Some((yes_id, off_id)) = checkbox_aps {
                let _ = write!(
                    dict,
                    " /AP << /N << /Yes {yes_id} 0 R /Off {off_id} 0 R >> >> /MK << /CA (4) >>"
                );
            }
        }
        WidgetKind::Choice {
            items,
            value,
            combo_editable,
        } => {
            let ff = ro_bit | (1 << 17) | if *combo_editable { 1 << 18 } else { 0 };
            let mut opts = String::new();
            for (pos, (disp, val)) in items.iter().enumerate() {
                if pos > 0 {
                    opts.push(' ');
                }
                if val.is_empty() || val == disp {
                    opts.push_str(&encode_pdf_text_string(disp));
                } else {
                    let _ = write!(
                        opts,
                        "[ {} {} ]",
                        encode_pdf_text_string(val),
                        encode_pdf_text_string(disp)
                    );
                }
            }
            let _ = write!(dict, " /FT /Ch /Ff {ff} /Opt [ {opts} ]");
            if !value.is_empty() {
                let _ = write!(dict, " /V {}", encode_pdf_text_string(value));
            }
            dict.push_str(" /DA (/Helv 10 Tf 0 g)");
        }
    }
    dict.push_str(" >>");
    dict
}

fn to_pdf_rect(rect: kurbo::Rect, page_height_pt: f64) -> (f64, f64, f64, f64) {
    let x0 = rect.x0.clamp(0.0, 14_400.0);
    let x1 = rect.x1.max(x0 + 6.0).clamp(0.0, 14_400.0);
    let y0 = (page_height_pt - rect.y1).clamp(0.0, 14_400.0);
    let y1 = (page_height_pt - rect.y0)
        .max(y0 + 8.0)
        .clamp(0.0, 14_400.0);
    (x0, y0, x1, y1)
}

fn encode_pdf_text_string(text: &str) -> String {
    if text.is_ascii() {
        let mut out = String::with_capacity(text.len() + 2);
        out.push('(');
        for ch in text.chars() {
            match ch {
                '(' => out.push_str("\\("),
                ')' => out.push_str("\\)"),
                '\\' => out.push_str("\\\\"),
                '\r' => out.push_str("\\r"),
                '\n' => out.push_str("\\n"),
                '\t' => out.push_str("\\t"),
                c if c.is_ascii_control() => out.push(' '),
                c => out.push(c),
            }
        }
        out.push(')');
        return out;
    }
    let mut hex = String::from("<FEFF");
    for code in text.encode_utf16() {
        let _ = write!(hex, "{code:04X}");
    }
    hex.push('>');
    hex
}

fn write_incremental_xref(out: &mut Vec<u8>, offsets: &BTreeMap<u32, (i32, usize)>) {
    out.extend_from_slice(b"xref\n");
    let entries: Vec<(u32, i32, usize)> = offsets
        .iter()
        .map(|(&id, &(g, off))| (id, g, off))
        .collect();
    let mut idx = 0usize;
    while idx < entries.len() {
        let start_id = entries[idx].0;
        let mut end = idx + 1;
        while end < entries.len() && entries[end].0 == entries[end - 1].0 + 1 {
            end += 1;
        }
        let header = format!("{start_id} {}\n", end - idx);
        out.extend_from_slice(header.as_bytes());
        for &(_, gen_num, off) in &entries[idx..end] {
            let line = format!("{off:010} {:05} n \n", gen_num.clamp(0, 65_535));
            out.extend_from_slice(line.as_bytes());
        }
        idx = end;
    }
}

fn collect_form_widgets(layout: &DocumentLayout) -> Vec<PdfFormWidget> {
    let mut raw: BTreeMap<(usize, PartId, u64), PdfFormWidget> = BTreeMap::new();
    let mut next_doc_order = 0usize;
    for (page_index, page) in layout.pages.iter().enumerate() {
        collect_widgets_from_page(page, page_index, &mut next_doc_order, &mut raw);
    }

    let mut list: Vec<PdfFormWidget> = raw.into_values().collect();
    list.sort_by_key(|w| (w.page_index, w.doc_order));

    let mut used_names = BTreeSet::new();
    for (idx, w) in list.iter_mut().enumerate() {
        let base = sanitize_pdf_field_base(&w.field_name);
        let mut candidate = base.clone();
        if !used_names.insert(candidate.clone()) {
            candidate = format!("{base}_{}", w.node_id);
            if !used_names.insert(candidate.clone()) {
                candidate = format!("{base}_{}_{idx}", w.node_id);
                used_names.insert(candidate.clone());
            }
        }
        w.field_name = candidate;
    }
    list
}

fn collect_widgets_from_page(
    page: &PageLayout,
    page_index: usize,
    next_doc_order: &mut usize,
    out: &mut BTreeMap<(usize, PartId, u64), PdfFormWidget>,
) {
    for hdr in page.headers.iter() {
        collect_widgets_from_blocks(&hdr.blocks, 0, page_index, next_doc_order, out);
    }
    for col in page.columns.iter() {
        collect_widgets_from_blocks(&col.blocks, 0, page_index, next_doc_order, out);
    }
    collect_widgets_from_blocks(&page.footnotes, 0, page_index, next_doc_order, out);
    collect_widgets_from_blocks(&page.endnotes, 0, page_index, next_doc_order, out);
    for ftr in page.footers.iter() {
        collect_widgets_from_blocks(&ftr.blocks, 0, page_index, next_doc_order, out);
    }
}

fn collect_widgets_from_blocks(
    blocks: &[BlockBox],
    depth: usize,
    page_index: usize,
    next_doc_order: &mut usize,
    out: &mut BTreeMap<(usize, PartId, u64), PdfFormWidget>,
) {
    if depth > MAX_TABLE_WALK_DEPTH {
        return;
    }
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                for ctl in p.sdt_controls.iter() {
                    record_control_box(ctl, &p.part_id, page_index, next_doc_order, out);
                }
            }
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_widgets_from_blocks(
                            &cell.blocks,
                            depth + 1,
                            page_index,
                            next_doc_order,
                            out,
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

fn choice_export_value(items: &[(String, String)], raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    for (disp, val) in items {
        if disp == raw || val == raw {
            return if val.is_empty() {
                disp.clone()
            } else {
                val.clone()
            };
        }
    }
    raw.to_owned()
}

fn record_control_box(
    ctl: &SdtControlBox,
    part_id: &PartId,
    page_index: usize,
    next_doc_order: &mut usize,
    out: &mut BTreeMap<(usize, PartId, u64), PdfFormWidget>,
) {
    if ctl.control_kind.as_ref() == "picture" || !rect_is_valid(ctl.rect) {
        return;
    }
    let value_str = if ctl.is_placeholder {
        String::new()
    } else {
        ctl.display_value.as_ref().to_owned()
    };
    if let Some(existing) = out.get_mut(&(page_index, part_id.clone(), ctl.node_id.0)) {
        existing.rect = kurbo::Rect::new(
            existing.rect.x0.min(ctl.rect.x0),
            existing.rect.y0.min(ctl.rect.y0),
            existing.rect.x1.max(ctl.rect.x1),
            existing.rect.y1.max(ctl.rect.y1),
        );
        if let WidgetKind::Text {
            ref mut value,
            ref mut multiline,
        } = existing.kind
        {
            *multiline = true;
            if !value_str.is_empty() && *value != value_str && !value.contains(&value_str) {
                if !value.is_empty() {
                    value.push('\n');
                }
                value.push_str(&value_str);
            }
        }
        return;
    }

    let kind = match ctl.control_kind.as_ref() {
        "checkbox" | "legacyCheckBox" => WidgetKind::Checkbox {
            checked: ctl.checked.unwrap_or(false),
        },
        "dropDownList" | "legacyDropDown" => WidgetKind::Choice {
            items: ctl.items.iter().cloned().collect(),
            value: choice_export_value(&ctl.items, &value_str),
            combo_editable: false,
        },
        "comboBox" => WidgetKind::Choice {
            items: ctl.items.iter().cloned().collect(),
            value: choice_export_value(&ctl.items, &value_str),
            combo_editable: true,
        },
        "richText" => WidgetKind::Text {
            multiline: value_str.contains('\n') || ctl.rect.height() > 20.0,
            value: value_str,
        },
        _ => WidgetKind::Text {
            multiline: value_str.contains('\n'),
            value: value_str,
        },
    };
    let field_name = ctl
        .tag
        .as_deref()
        .or(ctl.alias.as_deref())
        .unwrap_or("")
        .to_owned();
    let order = *next_doc_order;
    *next_doc_order = next_doc_order.saturating_add(1);
    out.insert(
        (page_index, part_id.clone(), ctl.node_id.0),
        PdfFormWidget {
            page_index,
            node_id: ctl.node_id.0,
            doc_order: order,
            tab_index: ctl.tab_index,
            field_name,
            tooltip: ctl.alias.as_deref().map(str::to_owned),
            read_only: matches!(
                ctl.lock,
                ContentControlLock::ContentLocked | ContentControlLock::SdtContentLocked
            ),
            rect: ctl.rect,
            kind,
        },
    );
}

fn rect_is_valid(r: kurbo::Rect) -> bool {
    r.x0.is_finite()
        && r.y0.is_finite()
        && r.x1.is_finite()
        && r.y1.is_finite()
        && r.width() > 0.0
        && r.height() > 0.0
}

fn sanitize_pdf_field_base(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') {
            out.push(ch);
        } else if ch.is_whitespace() && !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "field".to_owned()
    } else {
        trimmed.to_owned()
    }
}

struct TrailerMeta {
    startxref: usize,
    size: u32,
    info_ref: Option<String>,
}

fn parse_last_trailer_meta(pdf: &[u8]) -> Result<TrailerMeta, IoError> {
    let startxref_kw = find_last_subslice(pdf, b"startxref")
        .ok_or_else(|| IoError::PdfExport("missing startxref in base PDF".to_owned()))?;
    let after_kw = skip_ws(&pdf[startxref_kw + b"startxref".len()..]);
    let digits_end = after_kw
        .iter()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(after_kw.len());
    let startxref_str = std::str::from_utf8(&after_kw[..digits_end])
        .map_err(|_| IoError::PdfExport("non-utf8 startxref offset".to_owned()))?;
    let startxref = startxref_str
        .parse::<usize>()
        .map_err(|_| IoError::PdfExport("invalid startxref offset".to_owned()))?;

    let prefix = &pdf[..startxref_kw];
    let trailer_kw = find_last_subslice(prefix, b"trailer")
        .ok_or_else(|| IoError::PdfExport("missing trailer dictionary in base PDF".to_owned()))?;
    let trailer_dict = Dict::from_bytes(skip_ws(&prefix[trailer_kw + b"trailer".len()..]))
        .ok_or_else(|| IoError::PdfExport("invalid trailer dictionary in base PDF".to_owned()))?;
    let size = trailer_dict
        .get::<u32>(b"Size")
        .ok_or_else(|| IoError::PdfExport("missing /Size in base trailer".to_owned()))?;
    let info_ref = trailer_dict
        .get_ref(b"Info")
        .map(|r| format!("{} {} R", r.obj_number, r.gen_number));

    Ok(TrailerMeta {
        startxref,
        size,
        info_ref,
    })
}

fn find_last_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

fn skip_ws(mut bytes: &[u8]) -> &[u8] {
    while let Some((&b, rest)) = bytes.split_first() {
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0C' | b'\0') {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

fn rebuild_dict_replacing(
    dict: &Dict<'_>,
    skip_key: &[u8],
    extra_entries: &str,
) -> Result<String, IoError> {
    let raw = dict.data();
    let trimmed = trim_dict_delimiters(raw);
    let kept = strip_top_level_dict_key(trimmed, skip_key);
    let kept_str = std::str::from_utf8(&kept)
        .map_err(|_| IoError::PdfExport("non-UTF8 dictionary bytes in base PDF".to_owned()))?;
    let kept_trimmed = kept_str.trim();
    if kept_trimmed.is_empty() {
        Ok(format!("<< {extra_entries} >>"))
    } else if extra_entries.is_empty() {
        Ok(format!("<< {kept_trimmed} >>"))
    } else {
        Ok(format!("<< {kept_trimmed} {extra_entries} >>"))
    }
}

fn trim_dict_delimiters(bytes: &[u8]) -> &[u8] {
    let mut s = skip_ws(bytes);
    if let Some(after) = s.strip_prefix(b"<<") {
        s = after;
    }
    while let Some((&last, rest)) = s.split_last() {
        if matches!(last, b' ' | b'\t' | b'\r' | b'\n' | b'\x0C' | b'\0') {
            s = rest;
        } else {
            break;
        }
    }
    s.strip_suffix(b">>").unwrap_or(s)
}

fn is_pdf_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0C' | b'\0')
}

fn is_pdf_delim(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

fn skip_pdf_ws_and_comments(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if is_pdf_ws(bytes[i]) {
            i += 1;
        } else if bytes[i] == b'%' {
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
        } else {
            break;
        }
    }
    i
}

fn skip_pdf_paren_string(bytes: &[u8], mut i: usize) -> usize {
    if i >= bytes.len() || bytes[i] != b'(' {
        return i;
    }
    i += 1;
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'\\' => i = (i + 2).min(bytes.len()),
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth -= 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    i
}

fn skip_pdf_compound(bytes: &[u8], mut i: usize, depth: usize) -> usize {
    if depth > MAX_PDF_SCAN_DEPTH || i >= bytes.len() {
        return bytes.len();
    }
    if bytes[i..].starts_with(b"<<") {
        i += 2;
        while i < bytes.len() {
            i = skip_pdf_ws_and_comments(bytes, i);
            if bytes[i..].starts_with(b">>") {
                return i + 2;
            }
            i = skip_pdf_single_or_compound(bytes, i, depth + 1);
        }
        return bytes.len();
    }
    if bytes[i] == b'[' {
        i += 1;
        while i < bytes.len() {
            i = skip_pdf_ws_and_comments(bytes, i);
            if i < bytes.len() && bytes[i] == b']' {
                return i + 1;
            }
            i = skip_pdf_single_or_compound(bytes, i, depth + 1);
        }
        return bytes.len();
    }
    skip_pdf_single_or_compound(bytes, i, depth)
}

fn skip_pdf_single_or_compound(bytes: &[u8], i: usize, depth: usize) -> usize {
    if i >= bytes.len() {
        return i;
    }
    match bytes[i] {
        b'(' => skip_pdf_paren_string(bytes, i),
        b'<' if bytes[i..].starts_with(b"<<") => skip_pdf_compound(bytes, i, depth),
        b'[' => skip_pdf_compound(bytes, i, depth),
        b'<' => bytes[i..]
            .iter()
            .position(|&b| b == b'>')
            .map_or(bytes.len(), |off| i + off + 1),
        b'/' => {
            let mut end = i + 1;
            while end < bytes.len() && !is_pdf_ws(bytes[end]) && !is_pdf_delim(bytes[end]) {
                end += 1;
            }
            end
        }
        _ => {
            let mut end = i;
            while end < bytes.len() && !is_pdf_ws(bytes[end]) && !is_pdf_delim(bytes[end]) {
                end += 1;
            }
            end.max(i + 1)
        }
    }
}

fn skip_pdf_value(bytes: &[u8], start: usize) -> usize {
    let i = skip_pdf_ws_and_comments(bytes, start);
    if i >= bytes.len() {
        return i;
    }
    if bytes[i] == b'(' || bytes[i] == b'[' || bytes[i] == b'<' || bytes[i] == b'/' {
        return skip_pdf_compound(bytes, i, 0);
    }
    let tok1_end = skip_pdf_single_or_compound(bytes, i, 0);
    if bytes[i..tok1_end].iter().all(|b| b.is_ascii_digit()) {
        let j = skip_pdf_ws_and_comments(bytes, tok1_end);
        let tok2_end = skip_pdf_single_or_compound(bytes, j, 0);
        if j < tok2_end && bytes[j..tok2_end].iter().all(|b| b.is_ascii_digit()) {
            let k = skip_pdf_ws_and_comments(bytes, tok2_end);
            if k < bytes.len()
                && bytes[k] == b'R'
                && (k + 1 == bytes.len() || is_pdf_ws(bytes[k + 1]) || is_pdf_delim(bytes[k + 1]))
            {
                return k + 1;
            }
        }
    }
    tok1_end
}

fn strip_top_level_dict_key(inner: &[u8], target_key: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(inner.len());
    let mut i = 0usize;
    while i < inner.len() {
        let ws_end = skip_pdf_ws_and_comments(inner, i);
        if ws_end >= inner.len() {
            break;
        }
        if inner[ws_end] != b'/' {
            let next = skip_pdf_value(inner, ws_end);
            out.extend_from_slice(&inner[ws_end..next]);
            out.push(b' ');
            i = next;
            continue;
        }
        let key_end = skip_pdf_single_or_compound(inner, ws_end, 0);
        let key_name = &inner[ws_end + 1..key_end];
        let val_end = skip_pdf_value(inner, key_end);
        if key_name != target_key {
            out.extend_from_slice(&inner[ws_end..val_end]);
            out.push(b' ');
        }
        i = val_end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{encode_pdf_text_string, strip_top_level_dict_key, trim_dict_delimiters};

    #[test]
    fn strip_top_level_dict_key_preserves_siblings_and_nested_values() {
        let raw =
            b"<< /Type /Page /Parent 2 0 R /Annots [ 10 0 R << /A (x\\)y) >> ] /Contents 5 0 R >>";
        let inner = trim_dict_delimiters(raw);
        let stripped = strip_top_level_dict_key(inner, b"Annots");
        let s = std::str::from_utf8(&stripped).unwrap();
        assert!(s.contains("/Type /Page"));
        assert!(s.contains("/Parent 2 0 R"));
        assert!(s.contains("/Contents 5 0 R"));
        assert!(!s.contains("/Annots"));
    }

    #[test]
    fn encode_pdf_text_string_escapes_ascii_and_utf16be_unicode() {
        assert_eq!(encode_pdf_text_string("a(b)\\c"), "(a\\(b\\)\\\\c)");
        let uni = encode_pdf_text_string("☒ Café");
        assert!(uni.starts_with("<FEFF"));
        assert!(uni.ends_with('>'));
    }
}
