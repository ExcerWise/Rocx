//! Layout builders 1-5: Modern Resume, Business Letter, Executive Report, Service Invoice, Newsletter.

use std::fmt::Write as _;

use crate::errors::StoreError;

use super::ooxml_builder::{
    DotxPackageParts, ParaOptions, RunStyle, ScriptFontProfile, ThemePalette, assemble_dotx_zip,
    build_footer_xml, build_header_xml, build_multiline_run, build_numbering_xml, build_para,
    build_run, build_settings_xml, build_styles_xml, build_theme_xml,
};
use super::strings::LocaleTemplateStrings;
use super::table_helpers::{
    CellMargins, CellOptions, GeomKind, SectOptions, TableBordersKind, body_para,
    build_banner_block, build_callout_box, build_cell, build_row, build_sect_pr, build_table,
    geom_for_kind, heading_para, list_para, spacer_para, text_cell, wrap_document_xml,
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
    let script = ScriptFontProfile::new(lang_folder, &copy.ooxml_lang, "Segoe UI", "Calibri", false);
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
    let script =
        ScriptFontProfile::new(lang_folder, &copy.ooxml_lang, "Century Gothic", "Calibri", false);
    let geom = geom_for_kind(lang_folder, GeomKind::Standard);
    let total_w = geom.content_width();
    let jc = script.start_jc();

    let mut body = String::new();
    body.push_str(&spacer_para(420, &script));
    body.push_str(&build_banner_block(
        total_w,
        "1A3C6E",
        Some("D97706"),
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
        let fill = if r_idx % 2 == 1 {
            Some("F0F4FA")
        } else {
            None
        };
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
    let script =
        ScriptFontProfile::new(lang_folder, &copy.ooxml_lang, "Arial", "Arial", false);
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
        let fill = if r_idx % 2 == 1 {
            Some("FAF6F4")
        } else {
            None
        };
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
        "7A1C32",
        Some("B45309"),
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
