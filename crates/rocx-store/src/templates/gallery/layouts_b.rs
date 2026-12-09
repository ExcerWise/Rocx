//! Layout builders 6-10: Meeting Minutes, Academic Paper, Event Flyer, Award Certificate, Project Proposal.

use crate::errors::StoreError;

use super::ooxml_builder::{
    DotxPackageParts, ParaOptions, RunStyle, ScriptFontProfile, ThemePalette, assemble_dotx_zip,
    build_footer_xml, build_header_xml, build_numbering_xml, build_para, build_run,
    build_settings_xml, build_styles_xml, build_theme_xml,
};
use super::strings::LocaleTemplateStrings;
use super::table_helpers::{
    CellMargins, CellOptions, GeomKind, SectOptions, TableBordersKind, body_para,
    build_banner_block, build_callout_box, build_cell, build_row, build_sect_pr, build_table,
    geom_for_kind, heading_para, list_para, spacer_para, text_cell, wrap_document_xml,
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
        "0F6A73",
        Some("14B8A6"),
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
        let fill = if r_idx % 2 == 1 {
            Some("EBF7F8")
        } else {
            None
        };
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

pub fn build_event_flyer(
    lang_folder: &str,
    copy: &LocaleTemplateStrings,
) -> Result<Vec<u8>, StoreError> {
    let t = &copy.templates.event_flyer;
    let palette = ThemePalette {
        name: "Indigo Rose",
        dk1: "1E1B4B",
        lt1: "FFFFFF",
        dk2: "312E81",
        lt2: "F5F3FF",
        accent1: "312E81",
        accent2: "E11D48",
        accent3: "6366F1",
        accent4: "F43F5E",
        accent5: "4F46E5",
        accent6: "64748B",
        hlink: "E11D48",
        fol_hlink: "312E81",
        major_latin: "Century Gothic",
        minor_latin: "Segoe UI",
    };
    let script = ScriptFontProfile::new(
        lang_folder,
        &copy.ooxml_lang,
        "Century Gothic",
        "Segoe UI",
        false,
    );
    let geom = geom_for_kind(lang_folder, GeomKind::Compact);
    let total_w = geom.content_width();
    let jc = script.start_jc();

    let mut body = build_banner_block(
        total_w,
        "312E81",
        Some("E11D48"),
        Some(&t.kicker),
        &t.headline,
        &t.subheadline,
        38,
        &script,
    );
    body.push_str(&spacer_para(140, &script));

    let half_w = total_w / 2;
    let right_w = total_w.saturating_sub(half_w);
    let make_info_card = |w: u32, label: &str, val: &str| {
        let l_run = build_run(
            label,
            RunStyle {
                font: script.heading_font,
                is_heading: true,
                size_hp: 18,
                color: "E11D48",
                bold: true,
                italic: false,
                caps: true,
            },
            &script,
        );
        let mut v_paras = build_para(
            &ParaOptions {
                space_after: Some(40),
                jc: Some(jc),
                ..ParaOptions::default()
            },
            &l_run,
            &script,
        );
        for line in val.split('\n') {
            let r = build_run(
                line,
                RunStyle {
                    font: script.body_font,
                    is_heading: false,
                    size_hp: 19,
                    color: "1E1B4B",
                    bold: false,
                    italic: false,
                    caps: false,
                },
                &script,
            );
            v_paras.push_str(&build_para(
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
                width: w,
                fill: Some("F5F3FF"),
                border_top: Some(("6366F1", 12)),
                margins: Some(CellMargins {
                    top: 120,
                    right: 140,
                    bottom: 120,
                    left: 140,
                }),
                ..CellOptions::default()
            },
            &v_paras,
        )
    };
    let c1 = make_info_card(half_w, &t.when_label, &t.when_value);
    let c2 = make_info_card(right_w, &t.where_label, &t.where_value);
    body.push_str(&build_table(
        &[half_w, right_w],
        TableBordersKind::None,
        CellMargins::default(),
        &build_row(&format!("{c1}{c2}"), false),
        &script,
    ));

    body.push_str(&heading_para(
        &t.highlights_heading,
        "Heading1",
        None,
        Some("E11D48"),
        &script,
        "312E81",
        24,
    ));
    for item in &t.highlights {
        body.push_str(&list_para(item, 1, 20, &script));
    }
    body.push_str(&spacer_para(160, &script));

    let cta_cell = text_cell(
        total_w,
        &t.cta_text,
        RunStyle {
            font: script.heading_font,
            is_heading: true,
            size_hp: 20,
            color: "FFFFFF",
            bold: true,
            italic: false,
            caps: false,
        },
        "center",
        Some("E11D48"),
        None,
        &script,
    );
    body.push_str(&build_table(
        &[total_w],
        TableBordersKind::None,
        CellMargins::default(),
        &build_row(&cta_cell, false),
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
        numbering_xml: Some(build_numbering_xml("E11D48", &script)),
        header_xml: None,
        footer_xml: None,
    })
}

pub fn build_award_certificate(
    lang_folder: &str,
    copy: &LocaleTemplateStrings,
) -> Result<Vec<u8>, StoreError> {
    let t = &copy.templates.award_certificate;
    let palette = ThemePalette {
        name: "Imperial Gold",
        dk1: "102A43",
        lt1: "FFFFFF",
        dk2: "334E68",
        lt2: "FFFDF7",
        accent1: "102A43",
        accent2: "B8860B",
        accent3: "D97706",
        accent4: "627D98",
        accent5: "829AB1",
        accent6: "486581",
        hlink: "B8860B",
        fol_hlink: "102A43",
        major_latin: "Cambria",
        minor_latin: "Century Gothic",
    };
    let script = ScriptFontProfile::new(
        lang_folder,
        &copy.ooxml_lang,
        "Cambria",
        "Century Gothic",
        true,
    );
    let geom = geom_for_kind(lang_folder, GeomKind::Landscape);
    let total_w = geom.content_width();

    let mut body = String::new();
    let org_run = build_run(
        &t.org_name,
        RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp: 20,
            color: "B8860B",
            bold: true,
            italic: false,
            caps: true,
        },
        &script,
    );
    body.push_str(&build_para(
        &ParaOptions {
            space_after: Some(120),
            jc: Some("center"),
            ..ParaOptions::default()
        },
        &org_run,
        &script,
    ));

    let title_run = build_run(
        &t.title_text,
        RunStyle {
            font: script.heading_font,
            is_heading: true,
            size_hp: 56,
            color: "102A43",
            bold: true,
            italic: false,
            caps: false,
        },
        &script,
    );
    body.push_str(&build_para(
        &ParaOptions {
            border_bottom: Some(("B8860B", 18)),
            space_after: Some(100),
            jc: Some("center"),
            ..ParaOptions::default()
        },
        &title_run,
        &script,
    ));

    let sub_run = build_run(
        &t.subtitle_text,
        RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp: 22,
            color: "334E68",
            bold: false,
            italic: true,
            caps: false,
        },
        &script,
    );
    body.push_str(&build_para(
        &ParaOptions {
            space_after: Some(200),
            jc: Some("center"),
            ..ParaOptions::default()
        },
        &sub_run,
        &script,
    ));

    let lead_run = build_run(
        &t.presented_to_label,
        RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp: 21,
            color: "486581",
            bold: false,
            italic: false,
            caps: false,
        },
        &script,
    );
    body.push_str(&build_para(
        &ParaOptions {
            space_after: Some(80),
            jc: Some("center"),
            ..ParaOptions::default()
        },
        &lead_run,
        &script,
    ));

    let rec_run = build_run(
        &t.recipient_name,
        RunStyle {
            font: script.heading_font,
            is_heading: true,
            size_hp: 52,
            color: "102A43",
            bold: true,
            italic: true,
            caps: false,
        },
        &script,
    );
    body.push_str(&build_para(
        &ParaOptions {
            border_bottom: Some(("B8860B", 12)),
            shading_fill: Some("FFFDF7"),
            space_after: Some(180),
            jc: Some("center"),
            ..ParaOptions::default()
        },
        &rec_run,
        &script,
    ));

    let cit_run = build_run(
        &t.citation_body,
        RunStyle {
            font: script.body_font,
            is_heading: false,
            size_hp: 22,
            color: "334E68",
            bold: false,
            italic: false,
            caps: false,
        },
        &script,
    );
    body.push_str(&build_para(
        &ParaOptions {
            space_after: Some(260),
            line: Some(300),
            indent_left: Some(900),
            indent_right: Some(900),
            jc: Some("center"),
            ..ParaOptions::default()
        },
        &cit_run,
        &script,
    ));

    // Signature + Date 2-column block
    let col_w = total_w / 2;
    let right_w = total_w.saturating_sub(col_w);
    let sig_cell = |w: u32, top_val: &str, bottom_lbl: &str| {
        let p_top = build_para(
            &ParaOptions {
                border_bottom: Some(("102A43", 6)),
                space_after: Some(40),
                indent_left: Some(420),
                indent_right: Some(420),
                jc: Some("center"),
                ..ParaOptions::default()
            },
            &build_run(
                top_val,
                RunStyle {
                    font: script.heading_font,
                    is_heading: true,
                    size_hp: 22,
                    color: "102A43",
                    bold: true,
                    italic: false,
                    caps: false,
                },
                &script,
            ),
            &script,
        );
        let p_bot = build_para(
            &ParaOptions {
                space_after: Some(0),
                jc: Some("center"),
                ..ParaOptions::default()
            },
            &build_run(
                bottom_lbl,
                RunStyle {
                    font: script.body_font,
                    is_heading: false,
                    size_hp: 18,
                    color: "B8860B",
                    bold: true,
                    italic: false,
                    caps: true,
                },
                &script,
            ),
            &script,
        );
        build_cell(
            &CellOptions {
                width: w,
                margins: Some(CellMargins::default()),
                ..CellOptions::default()
            },
            &format!("{p_top}{p_bot}"),
        )
    };
    let c_date = sig_cell(col_w, &t.date_val, &t.date_label);
    let c_sig = sig_cell(right_w, &t.signature_val, &t.signature_label);
    body.push_str(&build_table(
        &[col_w, right_w],
        TableBordersKind::None,
        CellMargins::default(),
        &build_row(&format!("{c_date}{c_sig}"), false),
        &script,
    ));
    body.push_str(&spacer_para(0, &script));

    let sect = build_sect_pr(
        geom,
        SectOptions {
            v_align_center: true,
            page_border_color: Some("102A43"),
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
        styles_xml: build_styles_xml(&palette, &script, 21, 260),
        settings_xml: build_settings_xml(),
        theme_xml: build_theme_xml(&palette, &script),
        numbering_xml: None,
        header_xml: None,
        footer_xml: None,
    })
}

pub fn build_project_proposal(
    lang_folder: &str,
    copy: &LocaleTemplateStrings,
) -> Result<Vec<u8>, StoreError> {
    let t = &copy.templates.project_proposal;
    let palette = ThemePalette {
        name: "Emerald Teal",
        dk1: "0F172A",
        lt1: "FFFFFF",
        dk2: "334155",
        lt2: "ECFDF5",
        accent1: "065F46",
        accent2: "0D9488",
        accent3: "10B981",
        accent4: "64748B",
        accent5: "14B8A6",
        accent6: "475569",
        hlink: "0D9488",
        fol_hlink: "065F46",
        major_latin: "Segoe UI",
        minor_latin: "Segoe UI",
    };
    let script =
        ScriptFontProfile::new(lang_folder, &copy.ooxml_lang, "Segoe UI", "Segoe UI", false);
    let geom = geom_for_kind(lang_folder, GeomKind::Handbook);
    let total_w = geom.content_width();
    let jc = script.start_jc();
    let end_jc = script.end_jc();

    let mut body = build_banner_block(
        total_w,
        "065F46",
        Some("0D9488"),
        Some(&t.kicker),
        &t.doc_title,
        &t.subtitle,
        34,
        &script,
    );
    body.push_str(&spacer_para(120, &script));

    let l_w = (total_w * 28) / 100;
    let v_w = total_w.saturating_sub(l_w);
    let mut meta_rows = String::new();
    for (idx, (lbl, val)) in [
        (&t.meta_client_label, &t.meta_client_val),
        (&t.meta_ref_label, &t.meta_ref_val),
        (&t.meta_lead_label, &t.meta_lead_val),
        (&t.meta_date_label, &t.meta_date_val),
    ]
    .iter()
    .enumerate()
    {
        let c1 = text_cell(
            l_w,
            lbl,
            RunStyle {
                font: script.heading_font,
                is_heading: true,
                size_hp: 19,
                color: "065F46",
                bold: true,
                italic: false,
                caps: false,
            },
            jc,
            Some("ECFDF5"),
            Some(("CBD5E1", 4)),
            &script,
        );
        let c2 = text_cell(
            v_w,
            val,
            RunStyle {
                font: if idx == 1 {
                    script.mono_font
                } else {
                    script.body_font
                },
                is_heading: false,
                size_hp: 19,
                color: "0F172A",
                bold: idx == 1,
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
        &[l_w, v_w],
        TableBordersKind::HorizontalOnly("CBD5E1"),
        CellMargins::default(),
        &meta_rows,
        &script,
    ));

    body.push_str(&heading_para(
        &t.sec_overview_heading,
        "Heading1",
        Some("065F46"),
        None,
        &script,
        "065F46",
        24,
    ));
    body.push_str(&body_para(&t.sec_overview_body, "0F172A", 20, &script));

    body.push_str(&heading_para(
        &t.sec_objectives_heading,
        "Heading1",
        Some("065F46"),
        None,
        &script,
        "065F46",
        24,
    ));
    for obj in &t.objectives {
        body.push_str(&list_para(obj, 1, 20, &script));
    }

    body.push_str(&heading_para(
        &t.sec_milestones_heading,
        "Heading1",
        Some("065F46"),
        None,
        &script,
        "065F46",
        24,
    ));
    let m_w = [
        (total_w * 14) / 100,
        (total_w * 46) / 100,
        (total_w * 20) / 100,
        total_w.saturating_sub((total_w * 80) / 100),
    ];
    let mut m_rows = String::new();
    let mut hdr_cells = String::new();
    for (idx, h) in t.milestone_headers.iter().enumerate() {
        hdr_cells.push_str(&text_cell(
            m_w[idx],
            h,
            RunStyle {
                font: script.heading_font,
                is_heading: true,
                size_hp: 18,
                color: "FFFFFF",
                bold: true,
                italic: false,
                caps: false,
            },
            if idx == 1 { jc } else { "center" },
            Some("065F46"),
            None,
            &script,
        ));
    }
    m_rows.push_str(&build_row(&hdr_cells, true));
    for (r_idx, row) in t.milestone_rows.iter().enumerate() {
        let fill = if r_idx % 2 == 1 {
            Some("ECFDF5")
        } else {
            None
        };
        let mut cells = String::new();
        for (c_idx, val) in row.iter().enumerate() {
            let align = match c_idx {
                1 => jc,
                3 => end_jc,
                _ => "center",
            };
            cells.push_str(&text_cell(
                m_w[c_idx],
                val,
                RunStyle {
                    font: if c_idx == 0 || c_idx == 3 {
                        script.mono_font
                    } else {
                        script.body_font
                    },
                    is_heading: false,
                    size_hp: 18,
                    color: if c_idx == 0 { "065F46" } else { "0F172A" },
                    bold: c_idx == 0 || c_idx == 3,
                    italic: false,
                    caps: false,
                },
                align,
                fill,
                Some(("CBD5E1", 4)),
                &script,
            ));
        }
        m_rows.push_str(&build_row(&cells, false));
    }
    body.push_str(&build_table(
        &m_w,
        TableBordersKind::HorizontalOnly("CBD5E1"),
        CellMargins::default(),
        &m_rows,
        &script,
    ));

    body.push_str(&heading_para(
        &t.sec_signoff_heading,
        "Heading1",
        Some("065F46"),
        None,
        &script,
        "065F46",
        24,
    ));
    body.push_str(&build_callout_box(
        total_w,
        &t.meta_lead_val,
        &t.signoff_note,
        "0D9488",
        "ECFDF5",
        &script,
    ));
    body.push_str(&spacer_para(0, &script));

    let footer = build_footer_xml(&t.footer_note, None, Some("CBD5E1"), true, &script);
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
        styles_xml: build_styles_xml(&palette, &script, 20, 250),
        settings_xml: build_settings_xml(),
        theme_xml: build_theme_xml(&palette, &script),
        numbering_xml: Some(build_numbering_xml("0D9488", &script)),
        header_xml: None,
        footer_xml: Some(footer),
    })
}
