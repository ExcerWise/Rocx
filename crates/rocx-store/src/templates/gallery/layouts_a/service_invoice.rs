use super::*;

pub fn build_executive_report(
    lang_folder: &str,
    copy: &LocaleTemplateStrings,
) -> Result<Vec<u8>, StoreError> {
    let t = &copy.templates.executive_report;
    let palette = ThemePalette {
        name: "Cobalt Amber",
        dk1: "0F172A",
        lt1: "FFFFFF",
        dk2: "334155",
        lt2: "F0F4FA",
        accent1: "1A3C6E",
        accent2: "D97706",
        accent3: "2563EB",
        accent4: "64748B",
        accent5: "0EA5E9",
        accent6: "475569",
        hlink: "1A3C6E",
        fol_hlink: "334155",
        major_latin: "Century Gothic",
        minor_latin: "Calibri",
    };
    let script = ScriptFontProfile::new(
        lang_folder,
        &copy.ooxml_lang,
        "Century Gothic",
        "Calibri",
        false,
    );
    let geom = geom_for_kind(lang_folder, GeomKind::Standard);
    let total_w = geom.content_width();
    let jc = script.start_jc();

    let mut body = String::new();
    body.push_str(&spacer_para(420, &script));
    body.push_str(&build_banner_block(
        total_w,
        ("1A3C6E", Some("D97706")),
        Some(&t.cover_kicker),
        &t.cover_title,
        &t.cover_subtitle,
        46,
        &script,
    ));
    body.push_str(&spacer_para(480, &script));

    let label_w = (total_w * 32) / 100;
    let val_w = total_w.saturating_sub(label_w);
    let mut meta_rows = String::new();
    for (lbl, val) in [
        (&t.meta_prepared_for_label, &t.meta_prepared_for_val),
        (&t.meta_author_label, &t.meta_author_val),
        (&t.meta_date_label, &t.meta_date_val),
        (&t.meta_version_label, &t.meta_version_val),
    ] {
        let c1 = text_cell(
            label_w,
            lbl,
            RunStyle {
                font: script.heading_font,
                is_heading: true,
                size_hp: 20,
                color: "1A3C6E",
                bold: true,
                italic: false,
                caps: false,
            },
            jc,
            Some("F0F4FA"),
            Some(("CBD5E1", 4)),
            &script,
        );
        let c2 = text_cell(
            val_w,
            val,
            RunStyle {
                font: script.body_font,
                is_heading: false,
                size_hp: 20,
                color: "0F172A",
                bold: false,
                italic: false,
                caps: false,
            },
            jc,
            None,
            Some(("CBD5E1", 4)),
            &script,
        );
        meta_rows.push_str(&build_row(&format!("{c1}{c2}"), false));
    }
    body.push_str(&build_table(
        &[label_w, val_w],
        TableBordersKind::HorizontalOnly("CBD5E1"),
        CellMargins::default(),
        &meta_rows,
        &script,
    ));

    body.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);

    body.push_str(&heading_para(
        &t.exec_summary_heading,
        "Heading1",
        None,
        Some("D97706"),
        &script,
        "1A3C6E",
        28,
    ));
    body.push_str(&build_callout_box(
        total_w,
        &t.callout_title,
        &t.callout_body,
        "D97706",
        "F0F4FA",
        &script,
    ));
    body.push_str(&spacer_para(80, &script));

    body.push_str(&heading_para(
        &t.analysis_heading,
        "Heading1",
        None,
        Some("CBD5E1"),
        &script,
        "1A3C6E",
        28,
    ));
    body.push_str(&body_para(&t.analysis_body, "0F172A", 21, &script));

    body.push_str(&heading_para(
        &t.kpi_heading,
        "Heading2",
        None,
        None,
        &script,
        "D97706",
        23,
    ));
    let kpi_w = [
        (total_w * 40) / 100,
        (total_w * 20) / 100,
        (total_w * 20) / 100,
        total_w.saturating_sub((total_w * 80) / 100),
    ];
    let mut kpi_rows = String::new();
    let mut hdr_cells = String::new();
    for (idx, h) in t.kpi_headers.iter().enumerate() {
        hdr_cells.push_str(&text_cell(
            kpi_w[idx],
            h,
            RunStyle {
                font: script.heading_font,
                is_heading: true,
                size_hp: 19,
                color: "FFFFFF",
                bold: true,
                italic: false,
                caps: false,
            },
            if idx == 0 { jc } else { "center" },
            Some("1A3C6E"),
            None,
            &script,
        ));
    }
    kpi_rows.push_str(&build_row(&hdr_cells, true));

    for (r_idx, row) in t.kpi_rows.iter().enumerate() {
        let fill = if r_idx % 2 == 1 { Some("F0F4FA") } else { None };
        let mut cells = String::new();
        for (c_idx, val) in row.iter().enumerate() {
            cells.push_str(&text_cell(
                kpi_w[c_idx],
                val,
                RunStyle {
                    font: script.body_font,
                    is_heading: false,
                    size_hp: 19,
                    color: if c_idx == 3 { "1A3C6E" } else { "0F172A" },
                    bold: c_idx == 0 || c_idx == 3,
                    italic: false,
                    caps: false,
                },
                if c_idx == 0 { jc } else { "center" },
                fill,
                Some(("CBD5E1", 4)),
                &script,
            ));
        }
        kpi_rows.push_str(&build_row(&cells, false));
    }
    body.push_str(&build_table(
        &kpi_w,
        TableBordersKind::HorizontalOnly("CBD5E1"),
        CellMargins::default(),
        &kpi_rows,
        &script,
    ));

    body.push_str(&heading_para(
        &t.findings_heading,
        "Heading1",
        None,
        Some("CBD5E1"),
        &script,
        "1A3C6E",
        28,
    ));
    for item in &t.findings {
        body.push_str(&list_para(item, 1, 21, &script));
    }

    let header = build_header_xml(&t.header_text, "D97706", &script);
    let footer = build_footer_xml(
        &t.footer_label,
        Some((&t.page_label, &t.of_label)),
        Some("CBD5E1"),
        false,
        &script,
    );
    let sect = build_sect_pr(
        geom,
        SectOptions {
            has_header: true,
            has_footer: true,
            title_pg: true,
            bidi: script.is_rtl,
            ..SectOptions::default()
        },
    );

    assemble_dotx_zip(&DotxPackageParts {
        title: &t.title,
        category: &t.category,
        description: &t.description,
        ooxml_lang: &copy.ooxml_lang,
        document_xml: wrap_document_xml(&body, &sect),
        styles_xml: build_styles_xml(&palette, &script, 21, 264),
        settings_xml: build_settings_xml(),
        theme_xml: build_theme_xml(&palette, &script),
        numbering_xml: Some(build_numbering_xml("D97706", &script)),
        header_xml: Some(header),
        footer_xml: Some(footer),
    })
}

pub fn build_service_invoice(
    lang_folder: &str,
    copy: &LocaleTemplateStrings,
) -> Result<Vec<u8>, StoreError> {
    let t = &copy.templates.service_invoice;
    let palette = ThemePalette {
        name: "Charcoal Coral",
        dk1: "262A30",
        lt1: "FFFFFF",
        dk2: "4B5563",
        lt2: "FAF6F4",
        accent1: "C84B31",
        accent2: "262A30",
        accent3: "E07A5F",
        accent4: "6B7280",
        accent5: "9CA3AF",
        accent6: "374151",
        hlink: "C84B31",
        fol_hlink: "262A30",
        major_latin: "Arial",
        minor_latin: "Arial",
    };
    let script = ScriptFontProfile::new(lang_folder, &copy.ooxml_lang, "Arial", "Arial", false);
    let geom = geom_for_kind(lang_folder, GeomKind::NarrowBusiness);
    let total_w = geom.content_width();
    let jc = script.start_jc();
    let end_jc = script.end_jc();

    let hdr_left = (total_w * 65) / 100;
    let hdr_right = total_w.saturating_sub(hdr_left);
    let c_brand = {
        let r1 = build_run(
            &t.company_name,
            RunStyle {
                font: script.heading_font,
                is_heading: true,
                size_hp: 30,
                color: "FFFFFF",
                bold: true,
                italic: false,
                caps: false,
            },
            &script,
        );
        let p1 = build_para(
            &ParaOptions {
                space_after: Some(40),
                jc: Some(jc),
                ..ParaOptions::default()
            },
            &r1,
            &script,
        );
        let p2 = build_para(
            &ParaOptions {
                space_after: Some(0),
                jc: Some(jc),
                ..ParaOptions::default()
            },
            &build_multiline_run(
                &format!("{}\n{}", t.company_address, t.company_contact),
                RunStyle {
                    font: script.body_font,
                    is_heading: false,
                    size_hp: 17,
                    color: "D1D5DB",
                    bold: false,
                    italic: false,
                    caps: false,
                },
                &script,
            ),
            &script,
        );
        build_cell(
            &CellOptions {
                width: hdr_left,
                fill: Some("262A30"),
                border_bottom: Some(("C84B31", 24)),
                margins: Some(CellMargins {
                    top: 180,
                    right: 160,
                    bottom: 180,
                    left: 180,
                }),
                v_align: Some("center"),
                ..CellOptions::default()
            },
            &format!("{p1}{p2}"),
        )
    };
    let c_badge = text_cell(
        hdr_right,
        &t.invoice_badge,
        RunStyle {
            font: script.heading_font,
            is_heading: true,
            size_hp: 40,
            color: "FAF6F4",
            bold: true,
            italic: false,
            caps: true,
        },
        end_jc,
        Some("C84B31"),
        Some(("C84B31", 24)),
        &script,
    );

    let mut body = build_table(
        &[hdr_left, hdr_right],
        TableBordersKind::None,
        CellMargins::default(),
        &build_row(&format!("{c_brand}{c_badge}"), false),
        &script,
    );
    body.push_str(&spacer_para(160, &script));

    // Bill-To + Meta 2-col table
    let half_w = total_w / 2;
    let right_half = total_w.saturating_sub(half_w);
    let bill_cell = {
        let mut p = String::new();
        let h_run = build_run(
            &t.bill_to_heading,
            RunStyle {
                font: script.heading_font,
                is_heading: true,
                size_hp: 18,
                color: "C84B31",
                bold: true,
                italic: false,
                caps: true,
            },
            &script,
        );
        p.push_str(&build_para(
            &ParaOptions {
                space_after: Some(40),
                jc: Some(jc),
                ..ParaOptions::default()
            },
            &h_run,
            &script,
        ));
        for (idx, txt) in [&t.client_name, &t.client_address, &t.client_email]
            .iter()
            .enumerate()
        {
            let r = build_run(
                txt,
                RunStyle {
                    font: script.body_font,
                    is_heading: false,
                    size_hp: 19,
                    color: "262A30",
                    bold: idx == 0,
                    italic: false,
                    caps: false,
                },
                &script,
            );
            p.push_str(&build_para(
                &ParaOptions {
                    space_after: Some(20),
                    jc: Some(jc),
                    ..ParaOptions::default()
                },
                &r,
                &script,
            ));
        }
        build_cell(
            &CellOptions {
                width: half_w,
                fill: Some("FAF6F4"),
                margins: Some(CellMargins::default()),
                ..CellOptions::default()
            },
            &p,
        )
    };
    let meta_cell = {
        let mut p = String::new();
        let h_run = build_run(
            &t.meta_heading,
            RunStyle {
                font: script.heading_font,
                is_heading: true,
                size_hp: 18,
                color: "C84B31",
                bold: true,
                italic: false,
                caps: true,
            },
            &script,
        );
        p.push_str(&build_para(
            &ParaOptions {
                space_after: Some(40),
                jc: Some(end_jc),
                ..ParaOptions::default()
            },
            &h_run,
            &script,
        ));
        for (lbl, val) in [
            (&t.invoice_no_label, &t.invoice_no_val),
            (&t.issue_date_label, &t.issue_date_val),
            (&t.due_date_label, &t.due_date_val),
            (&t.po_label, &t.po_val),
        ] {
            let line = format!("{lbl}: {val}");
            let r = build_run(
                &line,
                RunStyle {
                    font: script.mono_font,
                    is_heading: false,
                    size_hp: 18,
                    color: "262A30",
                    bold: false,
                    italic: false,
                    caps: false,
                },
                &script,
            );
            p.push_str(&build_para(
                &ParaOptions {
                    space_after: Some(20),
                    jc: Some(end_jc),
                    ..ParaOptions::default()
                },
                &r,
                &script,
            ));
        }
        build_cell(
            &CellOptions {
                width: right_half,
                fill: Some("FAF6F4"),
                margins: Some(CellMargins::default()),
                ..CellOptions::default()
            },
            &p,
        )
    };
    body.push_str(&build_table(
        &[half_w, right_half],
        TableBordersKind::None,
        CellMargins::default(),
        &build_row(&format!("{bill_cell}{meta_cell}"), false),
        &script,
    ));
    body.push_str(&spacer_para(160, &script));

    // Line items table
    let col_w = [
        (total_w * 48) / 100,
        (total_w * 14) / 100,
        (total_w * 19) / 100,
        total_w.saturating_sub((total_w * 81) / 100),
    ];
    let mut item_rows = String::new();
    let mut hdr_cells = String::new();
    for (idx, h) in t.table_headers.iter().enumerate() {
        hdr_cells.push_str(&text_cell(
            col_w[idx],
            h,
            RunStyle {
                font: script.heading_font,
                is_heading: true,
                size_hp: 19,
                color: "FFFFFF",
                bold: true,
                italic: false,
                caps: false,
            },
            if idx == 0 { jc } else { end_jc },
            Some("262A30"),
            None,
            &script,
        ));
    }
    item_rows.push_str(&build_row(&hdr_cells, true));

    for (r_idx, row) in t.line_items.iter().enumerate() {
        let fill = if r_idx % 2 == 1 { Some("FAF6F4") } else { None };
        let mut cells = String::new();
        for (c_idx, val) in row.iter().enumerate() {
            let font = if c_idx >= 2 {
                script.mono_font
            } else {
                script.body_font
            };
            cells.push_str(&text_cell(
                col_w[c_idx],
                val,
                RunStyle {
                    font,
                    is_heading: false,
                    size_hp: 19,
                    color: "262A30",
                    bold: c_idx == 3,
                    italic: false,
                    caps: false,
                },
                if c_idx == 0 { jc } else { end_jc },
                fill,
                Some(("E5E7EB", 4)),
                &script,
            ));
        }
        item_rows.push_str(&build_row(&cells, false));
    }
    body.push_str(&build_table(
        &col_w,
        TableBordersKind::HorizontalOnly("E5E7EB"),
        CellMargins::default(),
        &item_rows,
        &script,
    ));
    body.push_str(&spacer_para(120, &script));

    // Totals summary table
    let spacer_w = (total_w * 56) / 100;
    let lbl_w = (total_w * 24) / 100;
    let amt_w = total_w.saturating_sub(spacer_w + lbl_w);
    let mut tot_rows = String::new();
    for (idx, (lbl, val)) in [
        (&t.subtotal_label, &t.subtotal_val),
        (&t.tax_label, &t.tax_val),
        (&t.total_label, &t.total_val),
    ]
    .iter()
    .enumerate()
    {
        let is_total = idx == 2;
        let fill = if is_total { Some("C84B31") } else { None };
        let fg = if is_total { "FFFFFF" } else { "262A30" };
        let c_empty = text_cell(
            spacer_w,
            "",
            RunStyle {
                font: script.body_font,
                is_heading: false,
                size_hp: 18,
                color: "262A30",
                bold: false,
                italic: false,
                caps: false,
            },
            jc,
            None,
            None,
            &script,
        );
        let c_lbl = text_cell(
            lbl_w,
            lbl,
            RunStyle {
                font: script.heading_font,
                is_heading: true,
                size_hp: if is_total { 21 } else { 19 },
                color: fg,
                bold: is_total,
                italic: false,
                caps: false,
            },
            jc,
            fill,
            Some(("E5E7EB", 4)),
            &script,
        );
        let c_val = text_cell(
            amt_w,
            val,
            RunStyle {
                font: script.mono_font,
                is_heading: false,
                size_hp: if is_total { 21 } else { 19 },
                color: fg,
                bold: true,
                italic: false,
                caps: false,
            },
            end_jc,
            fill,
            Some(("E5E7EB", 4)),
            &script,
        );
        tot_rows.push_str(&build_row(&format!("{c_empty}{c_lbl}{c_val}"), false));
    }
    body.push_str(&build_table(
        &[spacer_w, lbl_w, amt_w],
        TableBordersKind::None,
        CellMargins::default(),
        &tot_rows,
        &script,
    ));
    body.push_str(&spacer_para(160, &script));

    body.push_str(&build_callout_box(
        total_w,
        &t.terms_heading,
        &t.terms_body,
        "C84B31",
        "FAF6F4",
        &script,
    ));
    body.push_str(&spacer_para(0, &script));

    let sect = build_sect_pr(
        geom,
        SectOptions {
            bidi: script.is_rtl,
            ..SectOptions::default()
        },
    );

    assemble_dotx_zip(&DotxPackageParts {
        title: &t.title,
        category: &t.category,
        description: &t.description,
        ooxml_lang: &copy.ooxml_lang,
        document_xml: wrap_document_xml(&body, &sect),
        styles_xml: build_styles_xml(&palette, &script, 20, 250),
        settings_xml: build_settings_xml(),
        theme_xml: build_theme_xml(&palette, &script),
        numbering_xml: None,
        header_xml: None,
        footer_xml: None,
    })
}

pub fn build_newsletter(
    lang_folder: &str,
    copy: &LocaleTemplateStrings,
) -> Result<Vec<u8>, StoreError> {
    let t = &copy.templates.newsletter;
    let palette = ThemePalette {
        name: "Burgundy Sand",
        dk1: "1F2937",
        lt1: "FFFFFF",
        dk2: "4B5563",
        lt2: "FDF8F3",
        accent1: "7A1C32",
        accent2: "B45309",
        accent3: "9F1239",
        accent4: "78716C",
        accent5: "D97706",
        accent6: "57534E",
        hlink: "7A1C32",
        fol_hlink: "B45309",
        major_latin: "Cambria",
        minor_latin: "Arial",
    };
    let script = ScriptFontProfile::new(lang_folder, &copy.ooxml_lang, "Cambria", "Arial", true);
    let geom = geom_for_kind(lang_folder, GeomKind::Standard);
    let total_w = geom.content_width();

    let mut body = String::new();
    body.push_str(&build_banner_block(
        total_w,
        ("7A1C32", Some("B45309")),
        None,
        &t.masthead_title,
        &t.masthead_subtitle,
        44,
        &script,
    ));

    let issue_run = build_run(
        &t.issue_line,
        RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp: 18,
            color: "7A1C32",
            bold: true,
            italic: false,
            caps: false,
        },
        &script,
    );
    body.push_str(&build_para(
        &ParaOptions {
            border_bottom: Some(("B45309", 8)),
            shading_fill: Some("FDF8F3"),
            space_before: Some(60),
            space_after: Some(120),
            jc: Some("center"),
            ..ParaOptions::default()
        },
        &issue_run,
        &script,
    ));

    // Section 1 break paragraph (1-column masthead ends here).
    let sect1 = build_sect_pr(
        geom,
        SectOptions {
            has_footer: true,
            bidi: script.is_rtl,
            ..SectOptions::default()
        },
    );
    let _ = write!(body, "<w:p><w:pPr>{sect1}</w:pPr></w:p>");

    // Section 2: two-column editorial body with vertical divider.
    body.push_str(&heading_para(
        &t.lead_heading,
        "Heading1",
        None,
        Some("7A1C32"),
        &script,
        "7A1C32",
        26,
    ));
    for p in &t.lead_paragraphs {
        body.push_str(&body_para(p, "1F2937", 20, &script));
    }

    let col_w = total_w.saturating_sub(420) / 2;
    body.push_str(&build_callout_box(
        col_w,
        &t.spotlight_title,
        &t.spotlight_body,
        "B45309",
        "FDF8F3",
        &script,
    ));
    body.push_str(&spacer_para(80, &script));

    body.push_str(&heading_para(
        &t.side_heading,
        "Heading2",
        None,
        Some("B45309"),
        &script,
        "B45309",
        22,
    ));
    for p in &t.side_paragraphs {
        body.push_str(&body_para(p, "1F2937", 20, &script));
    }

    let footer = build_footer_xml(&t.footer_note, None, Some("B45309"), true, &script);
    let sect2 = build_sect_pr(
        geom,
        SectOptions {
            has_footer: true,
            continuous: true,
            cols_two_sep: true,
            bidi: script.is_rtl,
            ..SectOptions::default()
        },
    );

    assemble_dotx_zip(&DotxPackageParts {
        title: &t.title,
        category: &t.category,
        description: &t.description,
        ooxml_lang: &copy.ooxml_lang,
        document_xml: wrap_document_xml(&body, &sect2),
        styles_xml: build_styles_xml(&palette, &script, 20, 260),
        settings_xml: build_settings_xml(),
        theme_xml: build_theme_xml(&palette, &script),
        numbering_xml: None,
        header_xml: None,
        footer_xml: Some(footer),
    })
}
