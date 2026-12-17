use rocx_i18n::{Locale, catalog};

use crate::measurement::{LengthUnit, MeasurementSystem, StepModifier, eval_length_pt};
use crate::ui::dialogs::DialogHost;
use crate::ui::dialogs::formatting_dialogs::{
    BordersShadingDialogState, FontDialogState, ImageDimensionUnit, PageSetupDialogState,
    ParagraphDialogState, SpecialIndentKind,
};
use crate::ui::dialogs::style_dialogs::{ModifyStyleDialogState, NewStyleDialogState};

use super::{
    StepperValueKind, StylePreviewInput, apply_step_to_dialog_host, build_borders_preview_spec,
    build_font_preview_spec, build_page_setup_preview_spec, build_paragraph_preview_spec,
    build_style_preview_spec, default_length_step_pt, image_unit_step_pt, step_numeric_field,
};

fn verify_font_preview_spec(cat: &rocx_i18n::Catalog) {
    let mut font = FontDialogState {
        family: "Georgia".to_owned(),
        size_pt_text: "18 pt".to_owned(),
        bold: true,
        italic: true,
        underline: "double".to_owned(),
        double_strike: true,
        all_caps: true,
        subscript: true,
        letter_spacing_text: "2 pt".to_owned(),
        color_hex: "#1a2b3c".to_owned(),
        ..FontDialogState::default()
    };
    let f_spec = build_font_preview_spec(&font, cat);
    assert_eq!(f_spec.family, "Georgia");
    assert_eq!(f_spec.size_pt, 18.0);
    assert!(f_spec.bold && f_spec.italic && f_spec.has_underline && f_spec.double_strike);
    assert_eq!(f_spec.color_rgb, Some(0x1A2B3C));
    assert_eq!(f_spec.letter_spacing_pt, 2.0);
    assert_eq!(f_spec.sample_text, f_spec.sample_text.to_uppercase());
    assert!(f_spec.baseline_shift_px > 0.0);

    font.all_caps = false;
    font.small_caps = true;
    font.subscript = false;
    font.superscript = true;
    let f_spec2 = build_font_preview_spec(&font, cat);
    assert!(f_spec2.small_caps);
    assert!(f_spec2.baseline_shift_px < 0.0);

    font.clear_formatting = true;
    let f_cleared = build_font_preview_spec(&font, cat);
    assert!(f_cleared.clear_formatting && !f_cleared.bold && !f_cleared.has_underline);
}

fn verify_paragraph_preview_spec() {
    let mut para = ParagraphDialogState {
        alignment: "both".to_owned(),
        left_indent_pt_text: "1 cm + 5 mm".to_owned(),
        right_indent_pt_text: "1 cm".to_owned(),
        special_indent: SpecialIndentKind::FirstLine,
        special_by_pt_text: "1 cm".to_owned(),
        space_before_pt_text: "12 pt".to_owned(),
        space_after_pt_text: "6 pt".to_owned(),
        line_rule: "auto".to_owned(),
        line_value_text: "2".to_owned(),
        ..ParagraphDialogState::default()
    };
    let p_spec = build_paragraph_preview_spec(&para);
    assert_eq!(p_spec.alignment, "both");
    assert!(p_spec.left_indent_px > p_spec.right_indent_px);
    assert!(p_spec.first_line_offset_px > 0.0);
    assert_eq!(p_spec.subsequent_line_offset_px, 0.0);
    assert!(p_spec.space_before_px > p_spec.space_after_px);
    assert!((p_spec.line_widths_pct[0] - 1.0).abs() < 1e-4);

    para.special_indent = SpecialIndentKind::Hanging;
    para.line_rule = "exact".to_owned();
    para.line_value_text = "24 pt".to_owned();
    let p_hang = build_paragraph_preview_spec(&para);
    assert_eq!(p_hang.first_line_offset_px, 0.0);
    assert!(p_hang.subsequent_line_offset_px > 0.0);
    assert!(p_hang.line_gap_px >= 9.0);
}

fn verify_page_setup_preview_spec() {
    let mut page = PageSetupDialogState {
        orientation: "landscape".to_owned(),
        mirror_margins: true,
        gutter_text: "1 cm".to_owned(),
        columns_count_text: "3".to_owned(),
        columns_separator: true,
        vertical_align: "center".to_owned(),
        ..PageSetupDialogState::default()
    };
    let pg_spec = build_page_setup_preview_spec(&page);
    assert!(pg_spec.is_landscape);
    assert!(pg_spec.sheet_width_px > pg_spec.sheet_height_px);
    assert_eq!(pg_spec.sheet_count, 2);
    assert_eq!(pg_spec.column_count, 3);
    assert!(pg_spec.column_separator);
    assert!(pg_spec.gutter_px > 0.0);
    assert_eq!(pg_spec.vertical_align, "center");

    page.mirror_margins = false;
    page.orientation = "portrait".to_owned();
    page.columns_count_text = "12".to_owned();
    let pg_single = build_page_setup_preview_spec(&page);
    assert_eq!(pg_single.sheet_count, 1);
    assert!(pg_single.sheet_height_px > pg_single.sheet_width_px);
    assert_eq!(pg_single.actual_column_count, 12);
    assert_eq!(pg_single.column_count, 6);
}

fn verify_borders_and_style_preview_specs() {
    let mut bdr = BordersShadingDialogState {
        top: true,
        bottom: true,
        left: false,
        right: true,
        border_style: "double".to_owned(),
        width_eighths_pt: 16,
        color_hex: "336699".to_owned(),
        shading_fill_hex: "F5F7FA".to_owned(),
        validation_error: None,
    };
    let b_spec = build_borders_preview_spec(&bdr);
    assert!(b_spec.top && b_spec.bottom && !b_spec.left && b_spec.right);
    assert!(b_spec.is_double);
    assert_eq!(b_spec.border_color_rgb, Some(0x336699));
    assert_eq!(b_spec.shading_fill_rgb, Some(0xF5F7FA));
    assert!(b_spec.stroke_px >= 2.0);

    bdr.border_style = "dotted".to_owned();
    bdr.color_hex = "auto".to_owned();
    bdr.shading_fill_hex = "clear".to_owned();
    let b_dot = build_borders_preview_spec(&bdr);
    assert!(b_dot.is_dotted && !b_dot.is_double);
    assert_eq!(b_dot.border_color_rgb, None);
    assert_eq!(b_dot.shading_fill_rgb, None);

    let ns = NewStyleDialogState {
        font_family: "Garamond".to_owned(),
        font_size_pt: "14 pt".to_owned(),
        bold: true,
        color_hex: "224466".to_owned(),
        alignment: "center".to_owned(),
        space_before_pt: "10 pt".to_owned(),
        space_after_pt: "4 pt".to_owned(),
        ..NewStyleDialogState::default()
    };
    let ns_spec = build_style_preview_spec(&StylePreviewInput::from_new_style(&ns));
    assert_eq!(ns_spec.font_family, "Garamond");
    assert_eq!(ns_spec.size_pt, 14.0);
    assert!(ns_spec.bold);
    assert_eq!(ns_spec.color_rgb, Some(0x224466));
    assert_eq!(ns_spec.alignment, "center");
    assert!(ns_spec.space_before_px > ns_spec.space_after_px);

    let ms = ModifyStyleDialogState::default();
    let ms_spec = build_style_preview_spec(&StylePreviewInput::from_modify_style(&ms));
    assert_eq!(ms_spec.font_family, "Calibri");
}

mod numeric_stepper_steps;
