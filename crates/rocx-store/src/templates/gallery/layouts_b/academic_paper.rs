use super::{
    CellMargins, CellOptions, DotxPackageParts, GeomKind, LocaleTemplateStrings, ParaOptions,
    RunStyle, ScriptFontProfile, SectOptions, StoreError, TableBordersKind, ThemePalette,
    assemble_dotx_zip, build_banner_block, build_callout_box, build_cell, build_footer_xml,
    build_header_xml, build_numbering_xml, build_para, build_row, build_run, build_sect_pr,
    build_settings_xml, build_styles_xml, build_table, build_theme_xml, geom_for_kind,
    heading_para, list_para, spacer_para, text_cell, wrap_document_xml,
};

pub fn build_meeting_minutes(
    lang_folder: &str,
    copy: &LocaleTemplateStrings,
) -> Result<Vec<u8>, StoreError> {
    let t = &copy.templates.meeting_minutes;
    let palette = ThemePalette {
        name: "Teal Cyan",
        dk1: "0F172A",
        lt1: "FFFFFF",
        dk2: "334155",
        lt2: "EBF7F8",
        accent1: "0F6A73",
        accent2: "0E7490",
        accent3: "14B8A6",
        accent4: "64748B",
        accent5: "06B6D4",
        accent6: "475569",
        hlink: "0E7490",
        fol_hlink: "0F6A73",
        major_latin: "Calibri",
        minor_latin: "Calibri",
    };
    let script = ScriptFontProfile::new(lang_folder, &copy.ooxml_lang, "Calibri", "Calibri", false);
    let geom = geom_for_kind(lang_folder, GeomKind::Standard);
    let total_w = geom.content_width();
    let jc = script.start_jc();

    let mut body = build_banner_block(
        total_w,
        ("0F6A73", Some("14B8A6")),
        Some(&t.header_kicker),
        &t.doc_title,
        &t.meta_date_val,
        34,
        &script,
    );
    body.push_str(&spacer_para(120, &script));

    let label_w = (total_w * 20) / 100;
    let val_w = (total_w / 2).saturating_sub(label_w);
    let col_widths = [
        label_w,
        val_w,
        label_w,
        total_w.saturating_sub(label_w * 2 + val_w),
    ];
    let meta_pairs = [
        (
            (&t.meta_date_label, &t.meta_date_val),
            (&t.meta_time_label, &t.meta_time_val),
        ),
        (
            (&t.meta_location_label, &t.meta_location_val),
            (&t.meta_chair_label, &t.meta_chair_val),
        ),
        (
            (&t.meta_recorder_label, &t.meta_recorder_val),
            (&t.meta_attendees_label, &t.meta_attendees_val),
        ),
    ];
    let mut meta_rows = String::new();
    for ((l1, v1), (l2, v2)) in meta_pairs {
        let lbl_style = RunStyle {
            font: script.heading_font,
            is_heading: true,
            size_hp: 19,
            color: "0F6A73",
            bold: true,
            italic: false,
            caps: false,
        };
        let val_style = RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp: 19,
            color: "0F172A",
            bold: false,
            italic: false,
            caps: false,
        };
        let c1 = text_cell(
            col_widths[0],
            l1,
            lbl_style,
            jc,
            Some("EBF7F8"),
            Some(("CBD5E1", 4)),
            &script,
        );
        let c2 = text_cell(
            col_widths[1],
            v1,
            val_style,
            jc,
            None,
            Some(("CBD5E1", 4)),
            &script,
        );
        let c3 = text_cell(
            col_widths[2],
            l2,
            lbl_style,
            jc,
            Some("EBF7F8"),
            Some(("CBD5E1", 4)),
            &script,
        );
        let c4 = text_cell(
            col_widths[3],
            v2,
            val_style,
            jc,
            None,
            Some(("CBD5E1", 4)),
            &script,
        );
        meta_rows.push_str(&build_row(&format!("{c1}{c2}{c3}{c4}"), false));
    }
    body.push_str(&build_table(
        &col_widths,
        TableBordersKind::AllGrid("CBD5E1"),
        CellMargins::default(),
        &meta_rows,
        &script,
    ));

    body.push_str(&heading_para(
        &t.agenda_heading,
        "Heading1",
        None,
        Some("14B8A6"),
        &script,
        "0F6A73",
        26,
    ));
    for item in &t.agenda_items {
        body.push_str(&list_para(item, 2, 21, &script));
    }
    body.push_str(&spacer_para(80, &script));

    body.push_str(&build_callout_box(
        total_w,
        &t.decisions_heading,
        &t.decisions_body,
        "0F6A73",
        "EBF7F8",
        &script,
    ));

    body.push_str(&heading_para(
        &t.actions_heading,
        "Heading1",
        None,
        Some("14B8A6"),
        &script,
        "0F6A73",
        26,
    ));
    let act_w = [
        (total_w * 46) / 100,
        (total_w * 18) / 100,
        (total_w * 18) / 100,
        total_w.saturating_sub((total_w * 82) / 100),
    ];
    let mut act_rows = String::new();
    let mut hdr_cells = String::new();
    for (idx, h) in t.actions_headers.iter().enumerate() {
        hdr_cells.push_str(&text_cell(
            act_w[idx],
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
            Some("0F6A73"),
            None,
            &script,
        ));
    }
    act_rows.push_str(&build_row(&hdr_cells, true));
    for (r_idx, row) in t.actions_rows.iter().enumerate() {
        let fill = if r_idx % 2 == 1 { Some("EBF7F8") } else { None };
        let mut cells = String::new();
        for (c_idx, val) in row.iter().enumerate() {
            cells.push_str(&text_cell(
                act_w[c_idx],
                val,
                RunStyle {
                    font: script.body_font,
                    is_heading: false,
                    size_hp: 19,
                    color: if c_idx == 3 { "0E7490" } else { "0F172A" },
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
        act_rows.push_str(&build_row(&cells, false));
    }
    body.push_str(&build_table(
        &act_w,
        TableBordersKind::HorizontalOnly("CBD5E1"),
        CellMargins::default(),
        &act_rows,
        &script,
    ));
    body.push_str(&spacer_para(100, &script));

    let next_run = build_run(
        &t.next_meeting_note,
        RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp: 19,
            color: "475569",
            bold: false,
            italic: true,
            caps: false,
        },
        &script,
    );
    body.push_str(&build_para(
        &ParaOptions {
            space_after: Some(0),
            jc: Some(jc),
            ..ParaOptions::default()
        },
        &next_run,
        &script,
    ));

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
        styles_xml: build_styles_xml(&palette, &script, 21, 259),
        settings_xml: build_settings_xml(),
        theme_xml: build_theme_xml(&palette, &script),
        numbering_xml: Some(build_numbering_xml("0F6A73", &script)),
        header_xml: None,
        footer_xml: None,
    })
}

pub fn build_academic_paper(
    lang_folder: &str,
    copy: &LocaleTemplateStrings,
) -> Result<Vec<u8>, StoreError> {
    let t = &copy.templates.academic_paper;
    let palette = ThemePalette {
        name: "Oxford Ink",
        dk1: "1F2937",
        lt1: "FFFFFF",
        dk2: "374151",
        lt2: "F8FAFC",
        accent1: "6B1D2B",
        accent2: "1F2937",
        accent3: "991B1B",
        accent4: "6B7280",
        accent5: "475569",
        accent6: "9CA3AF",
        hlink: "6B1D2B",
        fol_hlink: "374151",
        major_latin: "Times New Roman",
        minor_latin: "Times New Roman",
    };
    let script = ScriptFontProfile::new(
        lang_folder,
        &copy.ooxml_lang,
        "Times New Roman",
        "Times New Roman",
        true,
    );
    let geom = geom_for_kind(lang_folder, GeomKind::Academic);
    let total_w = geom.content_width();
    let jc = script.start_jc();

    let mut body = String::new();
    let title_run = build_run(
        &t.paper_title,
        RunStyle {
            font: script.heading_font,
            is_heading: true,
            size_hp: 34,
            color: "1F2937",
            bold: true,
            italic: false,
            caps: false,
        },
        &script,
    );
    body.push_str(&build_para(
        &ParaOptions {
            space_before: Some(60),
            space_after: Some(80),
            line: Some(276),
            jc: Some("center"),
            ..ParaOptions::default()
        },
        &title_run,
        &script,
    ));
    let auth_run = build_run(
        &t.authors,
        RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp: 22,
            color: "6B1D2B",
            bold: true,
            italic: false,
            caps: false,
        },
        &script,
    );
    body.push_str(&build_para(
        &ParaOptions {
            space_after: Some(20),
            jc: Some("center"),
            ..ParaOptions::default()
        },
        &auth_run,
        &script,
    ));
    let aff_run = build_run(
        &t.affiliation,
        RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp: 20,
            color: "4B5563",
            bold: false,
            italic: true,
            caps: false,
        },
        &script,
    );
    body.push_str(&build_para(
        &ParaOptions {
            space_after: Some(180),
            jc: Some("center"),
            ..ParaOptions::default()
        },
        &aff_run,
        &script,
    ));

    // Abstract box
    let abs_content = format!(
        "{}{}{}",
        build_para(
            &ParaOptions {
                space_after: Some(40),
                jc: Some("center"),
                ..ParaOptions::default()
            },
            &build_run(
                &t.abstract_heading,
                RunStyle {
                    font: script.heading_font,
                    is_heading: true,
                    size_hp: 21,
                    color: "6B1D2B",
                    bold: true,
                    italic: false,
                    caps: true,
                },
                &script,
            ),
            &script,
        ),
        build_para(
            &ParaOptions {
                space_after: Some(60),
                line: Some(300),
                jc: Some(jc),
                ..ParaOptions::default()
            },
            &build_run(
                &t.abstract_body,
                RunStyle {
                    font: script.body_font,
                    is_heading: false,
                    size_hp: 20,
                    color: "1F2937",
                    bold: false,
                    italic: false,
                    caps: false,
                },
                &script,
            ),
            &script,
        ),
        build_para(
            &ParaOptions {
                space_after: Some(0),
                jc: Some(jc),
                ..ParaOptions::default()
            },
            &build_run(
                &t.keywords_line,
                RunStyle {
                    font: script.body_font,
                    is_heading: false,
                    size_hp: 19,
                    color: "4B5563",
                    bold: false,
                    italic: true,
                    caps: false,
                },
                &script,
            ),
            &script,
        )
    );
    let abs_cell = build_cell(
        &CellOptions {
            width: total_w,
            fill: Some("F8FAFC"),
            border_top: Some(("6B1D2B", 8)),
            border_bottom: Some(("6B1D2B", 8)),
            margins: Some(CellMargins {
                top: 120,
                right: 180,
                bottom: 120,
                left: 180,
            }),
            ..CellOptions::default()
        },
        &abs_content,
    );
    body.push_str(&build_table(
        &[total_w],
        TableBordersKind::None,
        CellMargins::default(),
        &build_row(&abs_cell, false),
        &script,
    ));

    let body_15 = |txt: &str| {
        let r = build_run(
            txt,
            RunStyle {
                font: script.body_font,
                is_heading: false,
                size_hp: 22,
                color: "1F2937",
                bold: false,
                italic: false,
                caps: false,
            },
            &script,
        );
        build_para(
            &ParaOptions {
                space_after: Some(100),
                line: Some(360),
                jc: Some(jc),
                ..ParaOptions::default()
            },
            &r,
            &script,
        )
    };

    body.push_str(&heading_para(
        &t.sec1_heading,
        "Heading1",
        None,
        None,
        &script,
        "6B1D2B",
        25,
    ));
    body.push_str(&body_15(&t.sec1_body));

    body.push_str(&heading_para(
        &t.sec2_heading,
        "Heading1",
        None,
        None,
        &script,
        "6B1D2B",
        25,
    ));
    body.push_str(&body_15(&t.sec2_body));

    let cap_run = build_run(
        &t.table_caption,
        RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp: 20,
            color: "1F2937",
            bold: true,
            italic: true,
            caps: false,
        },
        &script,
    );
    body.push_str(&build_para(
        &ParaOptions {
            keep_next: true,
            space_before: Some(80),
            space_after: Some(60),
            jc: Some(jc),
            ..ParaOptions::default()
        },
        &cap_run,
        &script,
    ));

    let t_w = [
        (total_w * 48) / 100,
        (total_w * 26) / 100,
        total_w.saturating_sub((total_w * 74) / 100),
    ];
    let mut t_rows = String::new();
    let mut hdr_cells = String::new();
    for (idx, h) in t.table_headers.iter().enumerate() {
        hdr_cells.push_str(&text_cell(
            t_w[idx],
            h,
            RunStyle {
                font: script.heading_font,
                is_heading: true,
                size_hp: 20,
                color: "1F2937",
                bold: true,
                italic: false,
                caps: false,
            },
            if idx == 0 { jc } else { "center" },
            None,
            Some(("1F2937", 8)),
            &script,
        ));
    }
    t_rows.push_str(&build_row(&hdr_cells, true));
    for row in &t.table_rows {
        let mut cells = String::new();
        for (c_idx, val) in row.iter().enumerate() {
            cells.push_str(&text_cell(
                t_w[c_idx],
                val,
                RunStyle {
                    font: script.body_font,
                    is_heading: false,
                    size_hp: 20,
                    color: "1F2937",
                    bold: false,
                    italic: false,
                    caps: false,
                },
                if c_idx == 0 { jc } else { "center" },
                None,
                None,
                &script,
            ));
        }
        t_rows.push_str(&build_row(&cells, false));
    }
    body.push_str(&build_table(
        &t_w,
        TableBordersKind::ThreeLineAcademic("1F2937"),
        CellMargins::default(),
        &t_rows,
        &script,
    ));

    body.push_str(&heading_para(
        &t.sec3_heading,
        "Heading1",
        None,
        None,
        &script,
        "6B1D2B",
        25,
    ));
    body.push_str(&body_15(&t.sec3_body));

    body.push_str(&heading_para(
        &t.references_heading,
        "Heading1",
        None,
        Some("CBD5E1"),
        &script,
        "6B1D2B",
        24,
    ));
    for rf in &t.references {
        let r = build_run(
            rf,
            RunStyle {
                font: script.body_font,
                is_heading: false,
                size_hp: 20,
                color: "1F2937",
                bold: false,
                italic: false,
                caps: false,
            },
            &script,
        );
        let (indent_left, indent_right) = if script.is_rtl {
            (None, Some(540))
        } else {
            (Some(540), None)
        };
        body.push_str(&build_para(
            &ParaOptions {
                space_after: Some(80),
                line: Some(276),
                indent_left,
                indent_right,
                hanging: Some(540),
                jc: Some(jc),
                ..ParaOptions::default()
            },
            &r,
            &script,
        ));
    }

    let header = build_header_xml(&t.running_header, "CBD5E1", &script);
    let footer = build_footer_xml("", Some(("", "")), None, true, &script);
    let sect = build_sect_pr(
        geom,
        SectOptions {
            has_header: true,
            has_footer: true,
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
        styles_xml: build_styles_xml(&palette, &script, 22, 360),
        settings_xml: build_settings_xml(),
        theme_xml: build_theme_xml(&palette, &script),
        numbering_xml: None,
        header_xml: Some(header),
        footer_xml: Some(footer),
    })
}
