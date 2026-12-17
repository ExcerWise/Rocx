use super::{
    CellMargins, CellOptions, DotxPackageParts, GeomKind, LocaleTemplateStrings, ParaOptions,
    RunStyle, ScriptFontProfile, SectOptions, StoreError, TableBordersKind, ThemePalette,
    assemble_dotx_zip, body_para, build_cell, build_footer_xml, build_multiline_run,
    build_numbering_xml, build_para, build_row, build_run, build_sect_pr, build_settings_xml,
    build_styles_xml, build_table, build_theme_xml, geom_for_kind, heading_para, list_para,
    spacer_para, wrap_document_xml,
};

pub fn build_modern_resume(
    lang_folder: &str,
    copy: &LocaleTemplateStrings,
) -> Result<Vec<u8>, StoreError> {
    let t = &copy.templates.modern_resume;
    let palette = ThemePalette {
        name: "Slate Navy",
        dk1: "1E293B",
        lt1: "FFFFFF",
        dk2: "334155",
        lt2: "EEF3F8",
        accent1: "1B365D",
        accent2: "2B6CB0",
        accent3: "3B82F6",
        accent4: "64748B",
        accent5: "0F766E",
        accent6: "475569",
        hlink: "2B6CB0",
        fol_hlink: "1B365D",
        major_latin: "Segoe UI",
        minor_latin: "Calibri",
    };
    let script =
        ScriptFontProfile::new(lang_folder, &copy.ooxml_lang, "Segoe UI", "Calibri", false);
    let geom = geom_for_kind(lang_folder, GeomKind::Standard);
    let total_w = geom.content_width();
    let sidebar_w = (total_w * 33) / 100;
    let main_w = total_w.saturating_sub(sidebar_w);
    let jc = script.start_jc();

    let mut side = String::new();
    let side_heading = |label: &str| {
        let r = build_run(
            label,
            RunStyle {
                font: script.heading_font,
                is_heading: true,
                size_hp: 21,
                color: "1B365D",
                bold: true,
                italic: false,
                caps: true,
            },
            &script,
        );
        build_para(
            &ParaOptions {
                border_bottom: Some(("2B6CB0", 8)),
                space_before: Some(140),
                space_after: Some(80),
                jc: Some(jc),
                ..ParaOptions::default()
            },
            &r,
            &script,
        )
    };
    let side_item = |text: &str| {
        let r = build_run(
            text,
            RunStyle {
                font: script.body_font,
                is_heading: false,
                size_hp: 19,
                color: "334155",
                bold: false,
                italic: false,
                caps: false,
            },
            &script,
        );
        build_para(
            &ParaOptions {
                space_after: Some(60),
                jc: Some(jc),
                ..ParaOptions::default()
            },
            &r,
            &script,
        )
    };

    side.push_str(&side_heading(&t.contact_heading));
    for info in [&t.email, &t.phone, &t.location, &t.website] {
        side.push_str(&side_item(info));
    }
    side.push_str(&side_heading(&t.skills_heading));
    for sk in &t.skills {
        side.push_str(&side_item(&format!("• {sk}")));
    }
    side.push_str(&side_heading(&t.languages_heading));
    for lg in &t.languages {
        side.push_str(&side_item(lg));
    }
    side.push_str(&side_heading(&t.certifications_heading));
    for cert in &t.certifications {
        side.push_str(&side_item(cert));
    }

    let mut main = String::new();
    let name_run = build_run(
        &t.full_name,
        RunStyle {
            font: script.heading_font,
            is_heading: true,
            size_hp: 44,
            color: "1B365D",
            bold: true,
            italic: false,
            caps: false,
        },
        &script,
    );
    main.push_str(&build_para(
        &ParaOptions {
            space_before: Some(40),
            space_after: Some(40),
            jc: Some(jc),
            ..ParaOptions::default()
        },
        &name_run,
        &script,
    ));
    let hl_run = build_run(
        &t.headline,
        RunStyle {
            font: script.heading_font,
            is_heading: true,
            size_hp: 24,
            color: "2B6CB0",
            bold: false,
            italic: false,
            caps: false,
        },
        &script,
    );
    main.push_str(&build_para(
        &ParaOptions {
            border_bottom: Some(("1B365D", 12)),
            space_after: Some(140),
            jc: Some(jc),
            ..ParaOptions::default()
        },
        &hl_run,
        &script,
    ));

    main.push_str(&heading_para(
        &t.summary_heading,
        "Heading1",
        None,
        Some("CBD5E1"),
        &script,
        "1B365D",
        24,
    ));
    main.push_str(&body_para(&t.summary_body, "1E293B", 20, &script));

    main.push_str(&heading_para(
        &t.experience_heading,
        "Heading1",
        None,
        Some("CBD5E1"),
        &script,
        "1B365D",
        24,
    ));

    for (role, period, bullets) in [
        (&t.exp1_role, &t.exp1_period, &t.exp1_bullets),
        (&t.exp2_role, &t.exp2_period, &t.exp2_bullets),
    ] {
        let r1 = build_run(
            role,
            RunStyle {
                font: script.heading_font,
                is_heading: true,
                size_hp: 21,
                color: "1E293B",
                bold: true,
                italic: false,
                caps: false,
            },
            &script,
        );
        main.push_str(&build_para(
            &ParaOptions {
                space_before: Some(80),
                space_after: Some(20),
                jc: Some(jc),
                ..ParaOptions::default()
            },
            &r1,
            &script,
        ));
        let p1 = build_run(
            period,
            RunStyle {
                font: script.body_font,
                is_heading: false,
                size_hp: 18,
                color: "2B6CB0",
                bold: false,
                italic: true,
                caps: false,
            },
            &script,
        );
        main.push_str(&build_para(
            &ParaOptions {
                space_after: Some(50),
                jc: Some(jc),
                ..ParaOptions::default()
            },
            &p1,
            &script,
        ));
        for b in bullets {
            main.push_str(&list_para(b, 1, 20, &script));
        }
    }

    main.push_str(&heading_para(
        &t.education_heading,
        "Heading1",
        None,
        Some("CBD5E1"),
        &script,
        "1B365D",
        24,
    ));
    let deg_run = build_run(
        &t.education_degree,
        RunStyle {
            font: script.heading_font,
            is_heading: true,
            size_hp: 20,
            color: "1E293B",
            bold: true,
            italic: false,
            caps: false,
        },
        &script,
    );
    main.push_str(&build_para(
        &ParaOptions {
            space_before: Some(60),
            space_after: Some(20),
            jc: Some(jc),
            ..ParaOptions::default()
        },
        &deg_run,
        &script,
    ));
    main.push_str(&body_para(&t.education_period, "64748B", 18, &script));

    let side_cell = build_cell(
        &CellOptions {
            width: sidebar_w,
            fill: Some("EEF3F8"),
            margins: Some(CellMargins {
                top: 160,
                right: 160,
                bottom: 160,
                left: 160,
            }),
            ..CellOptions::default()
        },
        &side,
    );
    let main_cell = build_cell(
        &CellOptions {
            width: main_w,
            margins: Some(CellMargins {
                top: 160,
                right: 160,
                bottom: 160,
                left: 220,
            }),
            ..CellOptions::default()
        },
        &main,
    );
    let tbl = build_table(
        &[sidebar_w, main_w],
        TableBordersKind::None,
        CellMargins::default(),
        &build_row(&format!("{side_cell}{main_cell}"), false),
        &script,
    );
    let body = format!("{tbl}{}", spacer_para(0, &script));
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
        styles_xml: build_styles_xml(&palette, &script, 20, 260),
        settings_xml: build_settings_xml(),
        theme_xml: build_theme_xml(&palette, &script),
        numbering_xml: Some(build_numbering_xml("2B6CB0", &script)),
        header_xml: None,
        footer_xml: None,
    })
}

pub fn build_business_letter(
    lang_folder: &str,
    copy: &LocaleTemplateStrings,
) -> Result<Vec<u8>, StoreError> {
    let t = &copy.templates.business_letter;
    let palette = ThemePalette {
        name: "Forest Evergreen",
        dk1: "1F2937",
        lt1: "FFFFFF",
        dk2: "374151",
        lt2: "F2F7F4",
        accent1: "1E4D3B",
        accent2: "2E7D5B",
        accent3: "10B981",
        accent4: "6B7280",
        accent5: "0F766E",
        accent6: "4B5563",
        hlink: "2E7D5B",
        fol_hlink: "1E4D3B",
        major_latin: "Cambria",
        minor_latin: "Calibri",
    };
    let script = ScriptFontProfile::new(lang_folder, &copy.ooxml_lang, "Cambria", "Calibri", true);
    let geom = geom_for_kind(lang_folder, GeomKind::Standard);
    let total_w = geom.content_width();
    let jc = script.start_jc();
    let end_jc = script.end_jc();

    let left_w = (total_w * 58) / 100;
    let right_w = total_w.saturating_sub(left_w);

    let brand_cell = {
        let r1 = build_run(
            &t.sender_company,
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
        let r2 = build_run(
            &t.sender_tagline,
            RunStyle {
                font: script.body_font,
                is_heading: false,
                size_hp: 18,
                color: "D1FAE5",
                bold: false,
                italic: false,
                caps: false,
            },
            &script,
        );
        let p1 = build_para(
            &ParaOptions {
                space_after: Some(20),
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
            &r2,
            &script,
        );
        build_cell(
            &CellOptions {
                width: left_w,
                fill: Some("1E4D3B"),
                border_bottom: Some(("2E7D5B", 18)),
                margins: Some(CellMargins {
                    top: 160,
                    right: 160,
                    bottom: 160,
                    left: 180,
                }),
                v_align: Some("center"),
                ..CellOptions::default()
            },
            &format!("{p1}{p2}"),
        )
    };
    let contact_cell = {
        let r1 = build_run(
            &t.sender_address,
            RunStyle {
                font: script.body_font,
                is_heading: false,
                size_hp: 17,
                color: "ECFDF5",
                bold: false,
                italic: false,
                caps: false,
            },
            &script,
        );
        let r2 = build_run(
            &t.sender_contact,
            RunStyle {
                font: script.body_font,
                is_heading: false,
                size_hp: 17,
                color: "D1FAE5",
                bold: false,
                italic: false,
                caps: false,
            },
            &script,
        );
        let p1 = build_para(
            &ParaOptions {
                space_after: Some(20),
                jc: Some(end_jc),
                ..ParaOptions::default()
            },
            &r1,
            &script,
        );
        let p2 = build_para(
            &ParaOptions {
                space_after: Some(0),
                jc: Some(end_jc),
                ..ParaOptions::default()
            },
            &r2,
            &script,
        );
        build_cell(
            &CellOptions {
                width: right_w,
                fill: Some("1E4D3B"),
                border_bottom: Some(("2E7D5B", 18)),
                margins: Some(CellMargins {
                    top: 160,
                    right: 180,
                    bottom: 160,
                    left: 160,
                }),
                v_align: Some("center"),
                ..CellOptions::default()
            },
            &format!("{p1}{p2}"),
        )
    };

    let mut body = build_table(
        &[left_w, right_w],
        TableBordersKind::None,
        CellMargins::default(),
        &build_row(&format!("{brand_cell}{contact_cell}"), false),
        &script,
    );
    body.push_str(&spacer_para(180, &script));

    let date_run = build_run(
        &t.date_line,
        RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp: 21,
            color: "4B5563",
            bold: false,
            italic: false,
            caps: false,
        },
        &script,
    );
    body.push_str(&build_para(
        &ParaOptions {
            space_after: Some(160),
            jc: Some(end_jc),
            ..ParaOptions::default()
        },
        &date_run,
        &script,
    ));

    for (idx, line) in [
        &t.recipient_name,
        &t.recipient_title,
        &t.recipient_company,
        &t.recipient_address,
    ]
    .iter()
    .enumerate()
    {
        let r = build_run(
            line,
            RunStyle {
                font: script.body_font,
                is_heading: false,
                size_hp: 21,
                color: "1F2937",
                bold: idx == 0,
                italic: false,
                caps: false,
            },
            &script,
        );
        body.push_str(&build_para(
            &ParaOptions {
                space_after: Some(if idx == 3 { 180 } else { 20 }),
                jc: Some(jc),
                ..ParaOptions::default()
            },
            &r,
            &script,
        ));
    }

    let subj_run = build_run(
        &t.subject,
        RunStyle {
            font: script.heading_font,
            is_heading: true,
            size_hp: 23,
            color: "1E4D3B",
            bold: true,
            italic: false,
            caps: false,
        },
        &script,
    );
    body.push_str(&build_para(
        &ParaOptions {
            border_bottom: Some(("2E7D5B", 8)),
            shading_fill: Some("F2F7F4"),
            space_before: Some(40),
            space_after: Some(180),
            jc: Some(jc),
            ..ParaOptions::default()
        },
        &subj_run,
        &script,
    ));

    let sal_run = build_run(
        &t.salutation,
        RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp: 22,
            color: "1F2937",
            bold: true,
            italic: false,
            caps: false,
        },
        &script,
    );
    body.push_str(&build_para(
        &ParaOptions {
            space_after: Some(120),
            jc: Some(jc),
            ..ParaOptions::default()
        },
        &sal_run,
        &script,
    ));

    for para_txt in &t.body_paragraphs {
        body.push_str(&body_para(para_txt, "1F2937", 22, &script));
    }

    let closing_run = build_multiline_run(
        &t.closing,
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
    body.push_str(&build_para(
        &ParaOptions {
            space_before: Some(160),
            space_after: Some(260),
            jc: Some(jc),
            ..ParaOptions::default()
        },
        &closing_run,
        &script,
    ));

    let signer_run = build_run(
        &t.signer_name,
        RunStyle {
            font: script.heading_font,
            is_heading: true,
            size_hp: 23,
            color: "1E4D3B",
            bold: true,
            italic: false,
            caps: false,
        },
        &script,
    );
    body.push_str(&build_para(
        &ParaOptions {
            space_after: Some(20),
            jc: Some(jc),
            ..ParaOptions::default()
        },
        &signer_run,
        &script,
    ));
    body.push_str(&body_para(&t.signer_role, "4B5563", 20, &script));

    let footer = build_footer_xml(&t.footer_note, None, Some("D1FAE5"), true, &script);
    let sect = build_sect_pr(
        geom,
        SectOptions {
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
        styles_xml: build_styles_xml(&palette, &script, 22, 276),
        settings_xml: build_settings_xml(),
        theme_xml: build_theme_xml(&palette, &script),
        numbering_xml: None,
        header_xml: None,
        footer_xml: Some(footer),
    })
}
