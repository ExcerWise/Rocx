use super::*;

pub(super) fn region_overlay_from_draft(
    draft: &super::super::style_dialogs::TableRegionDraft,
) -> TableRegionOverlay {
    let border_style = if draft.border_style == "inherit" {
        None
    } else {
        Some(draft.border_style.clone())
    };
    TableRegionOverlay {
        fill_hex: clean_preview_hex(&draft.cell_fill_hex),
        text_color_hex: clean_preview_hex(&draft.text_color_hex),
        bold: (draft.bold || draft.had_region_r_pr).then_some(draft.bold),
        italic: (draft.italic || draft.had_region_r_pr).then_some(draft.italic),
        border_style,
        border_color_hex: clean_preview_hex(&draft.border_color_hex),
        vertical_align: (!draft.cell_vertical_align.is_empty())
            .then(|| draft.cell_vertical_align.clone()),
    }
}

pub(super) fn region_overlay_from_dialog_state(st: &TableStyleDialogState) -> TableRegionOverlay {
    region_overlay_from_draft(&super::super::style_dialogs::TableRegionDraft::from_state(
        st,
    ))
}

pub(super) fn region_overlay_from_def(
    st: &TableStyleDialogState,
    region: Option<TableStyleRegion>,
) -> TableRegionOverlay {
    if region == st.region {
        if st.remove_region && st.region.is_some() {
            return TableRegionOverlay::default();
        }
        return region_overlay_from_dialog_state(st);
    }
    let reg_key = region.map(TableStyleRegion::as_wml_str);
    if let Some(draft) = st.staged_regions.get(&reg_key) {
        if draft.remove_region && region.is_some() {
            return TableRegionOverlay::default();
        }
        return region_overlay_from_draft(draft);
    }
    let Some(def) = st.style_defs.get(&st.style_id) else {
        return TableRegionOverlay::default();
    };
    let (tc_pr, tc_borders, tbl_borders, r_pr) = match region {
        None => (
            def.tc_pr.as_slice(),
            def.tc_borders.as_slice(),
            def.tbl_borders.as_slice(),
            def.r_pr.as_slice(),
        ),
        Some(r) => {
            let Some(cond) = def.tbl_style_pr.iter().find(|c| c.region == r) else {
                return TableRegionOverlay::default();
            };
            (
                cond.tc_pr.as_slice(),
                cond.tc_borders.as_slice(),
                cond.tbl_borders.as_slice(),
                cond.r_pr.as_slice(),
            )
        }
    };
    let fill_hex = tc_pr
        .iter()
        .find(|p| p.local_name == "shd")
        .and_then(|p| p.attributes.get("fill"))
        .and_then(|f| clean_preview_hex(f));
    let vertical_align = tc_pr
        .iter()
        .rfind(|p| p.local_name == "vAlign")
        .and_then(|p| p.attributes.get("val"))
        .cloned();
    let borders = if !tc_borders.is_empty() {
        tc_borders
    } else {
        tbl_borders
    };
    let first_border = borders
        .iter()
        .find(|b| b.val != "nil")
        .or_else(|| borders.first());
    let border_style = first_border.map(|b| b.val.clone());
    let border_color_hex = first_border
        .and_then(|b| b.color.as_deref())
        .and_then(clean_preview_hex);
    let rpr_flag = |name: &str| {
        r_pr.iter().rfind(|p| p.local_name == name).map(|p| {
            p.attributes
                .get("val")
                .is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off"))
        })
    };
    let text_color_hex = r_pr
        .iter()
        .rfind(|p| p.local_name == "color")
        .and_then(|p| p.attributes.get("val"))
        .and_then(|v| clean_preview_hex(v));
    TableRegionOverlay {
        fill_hex,
        text_color_hex,
        bold: rpr_flag("b"),
        italic: rpr_flag("i"),
        border_style,
        border_color_hex,
        vertical_align,
    }
}

pub(super) fn apply_table_overlay(cell: &mut TableStylePreviewCellSpec, ov: &TableRegionOverlay) {
    if let Some(ref f) = ov.fill_hex {
        cell.fill_hex = Some(f.clone());
    }
    if let Some(ref c) = ov.text_color_hex {
        cell.text_color_hex = Some(c.clone());
    }
    if let Some(b) = ov.bold {
        cell.bold = b;
    }
    if let Some(i) = ov.italic {
        cell.italic = i;
    }
    if let Some(ref bs) = ov.border_style {
        cell.border_style = bs.clone();
    }
    if let Some(ref bc) = ov.border_color_hex {
        cell.border_color_hex = Some(bc.clone());
    }
    if let Some(ref va) = ov.vertical_align {
        cell.vertical_align = va.clone();
    }
}

/// Builds the pure 4x4 OOXML composite preview matrix for [`render_table_style_live_preview`].
#[must_use]
pub fn build_table_style_preview_spec(st: &TableStyleDialogState) -> TableStylePreviewSpec {
    let rb = st
        .row_band_size_text
        .trim()
        .parse::<usize>()
        .unwrap_or(1)
        .clamp(1, 8);
    let cb = st
        .col_band_size_text
        .trim()
        .parse::<usize>()
        .unwrap_or(1)
        .clamp(1, 8);
    let table_fill_hex = if st.region.is_none() {
        clean_preview_hex(&st.tbl_fill_hex)
    } else {
        st.style_defs.get(&st.style_id).and_then(|d| {
            d.tbl_pr
                .iter()
                .find(|p| p.local_name == "shd")
                .and_then(|p| p.attributes.get("fill"))
                .and_then(|f| clean_preview_hex(f))
        })
    };

    let base = region_overlay_from_def(st, None);
    let whole = region_overlay_from_def(st, Some(TableStyleRegion::WholeTable));
    let b1h = region_overlay_from_def(st, Some(TableStyleRegion::Band1Horz));
    let b2h = region_overlay_from_def(st, Some(TableStyleRegion::Band2Horz));
    let b1v = region_overlay_from_def(st, Some(TableStyleRegion::Band1Vert));
    let b2v = region_overlay_from_def(st, Some(TableStyleRegion::Band2Vert));
    let fcol = region_overlay_from_def(st, Some(TableStyleRegion::FirstCol));
    let lcol = region_overlay_from_def(st, Some(TableStyleRegion::LastCol));
    let frow = region_overlay_from_def(st, Some(TableStyleRegion::FirstRow));
    let lrow = region_overlay_from_def(st, Some(TableStyleRegion::LastRow));
    let nw = region_overlay_from_def(st, Some(TableStyleRegion::NwCell));
    let ne = region_overlay_from_def(st, Some(TableStyleRegion::NeCell));
    let sw = region_overlay_from_def(st, Some(TableStyleRegion::SwCell));
    let se = region_overlay_from_def(st, Some(TableStyleRegion::SeCell));

    let mut cells: [[TableStylePreviewCellSpec; 4]; 4] = Default::default();
    for (r, row_cells) in cells.iter_mut().enumerate() {
        for (c, cell) in row_cells.iter_mut().enumerate() {
            apply_table_overlay(cell, &base);
            apply_table_overlay(cell, &whole);
            if c > 0 && c < 3 {
                let band = if ((c - 1) / cb).is_multiple_of(2) {
                    &b1v
                } else {
                    &b2v
                };
                apply_table_overlay(cell, band);
            }
            if r > 0 && r < 3 {
                let band = if ((r - 1) / rb).is_multiple_of(2) {
                    &b1h
                } else {
                    &b2h
                };
                apply_table_overlay(cell, band);
            }
            if c == 0 {
                apply_table_overlay(cell, &fcol);
            } else if c == 3 {
                apply_table_overlay(cell, &lcol);
            }
            if r == 0 {
                apply_table_overlay(cell, &frow);
            } else if r == 3 {
                apply_table_overlay(cell, &lrow);
            }
            match (r, c) {
                (0, 0) => apply_table_overlay(cell, &nw),
                (0, 3) => apply_table_overlay(cell, &ne),
                (3, 0) => apply_table_overlay(cell, &sw),
                (3, 3) => apply_table_overlay(cell, &se),
                _ => {}
            }
        }
    }

    TableStylePreviewSpec {
        style_id: st.style_id.clone(),
        table_fill_hex,
        cells,
    }
}

/// Renders the live 4x4 color/border/banding/typography matrix for `ActiveDialog::TableStyle`.
#[must_use]
pub fn render_table_style_live_preview(
    st: &TableStyleDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_table_style_preview_spec(st);
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);
    let mut matrix = v_flex().w_full().rounded_sm().overflow_hidden();
    if let Some(bg_hex) = spec.table_fill_hex.as_deref().and_then(parse_rgb_u24) {
        matrix = matrix.bg(rgb(bg_hex));
    }
    let labels = [
        ["H1", "Hdr", "Hdr", "Tot"],
        ["C1", "Aa", "12", "R1"],
        ["C2", "Bb", "34", "R2"],
        ["Sum", "99", "88", "44"],
    ];

    for (r, row_cells) in spec.cells.iter().enumerate() {
        let mut row_el = h_flex().flex_row_dir(cx).w_full();
        for (c, cell) in row_cells.iter().enumerate() {
            let bdr_px = match cell.border_style.as_str() {
                "none" | "nil" => 0.0,
                "double" => 2.0,
                _ => 1.0,
            };
            let bdr_color: Hsla = cell
                .border_color_hex
                .as_deref()
                .and_then(parse_rgb_u24)
                .map_or(tokens.page_border, |hex| rgb(hex).into());
            let ink: Hsla = cell
                .text_color_hex
                .as_deref()
                .and_then(parse_rgb_u24)
                .map_or(tokens.caret, |hex| rgb(hex).into());
            let mut text = div()
                .text_xs()
                .font_weight(if cell.bold {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(ink)
                .child(labels[r][c]);
            if cell.italic {
                text = text.italic();
            }
            let mut cell_box = div()
                .flex_1()
                .h(px(24.0))
                .px_1p5()
                .py_0p5()
                .flex()
                .justify_center()
                .border_color(bdr_color);
            cell_box = match cell.vertical_align.as_str() {
                "center" => cell_box.items_center(),
                "bottom" => cell_box.items_end(),
                _ => cell_box.items_start(),
            };
            if bdr_px > 0.0 {
                cell_box = cell_box.border_1();
            }
            if let Some(fill) = cell.fill_hex.as_deref().and_then(parse_rgb_u24) {
                cell_box = cell_box.bg(rgb(fill));
            }
            row_el = row_el.child(cell_box.child(text));
        }
        matrix = matrix.child(row_el);
    }

    let summary = format!("{} · 4×4", spec.style_id);
    preview_card_shell(
        cat.translate("dialogs.preview"),
        summary,
        matrix.into_any_element(),
        &tokens,
        cx,
    )
}
