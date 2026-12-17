use std::collections::BTreeSet;

use gpui_kit::{Bounds, point, px, size};
use rocx_commands::regex_engine::CompiledRegex;
use rocx_contracts::{FindMatchMode, FormValidationRule};
use rocx_i18n::{Locale, catalog};
use rocx_store::validate_form_field_value;

use crate::ui::help::format_help_url_with_anchor;

use super::{
    REGEX_HELP_ROUTE, REGEX_HELP_SCROLLBAR_GUTTER_PX, REGEX_HELP_SECTIONS,
    REGEX_HELP_WINDOW_HEIGHT_PX, REGEX_HELP_WINDOW_WIDTH_PX, RegexHelpContext,
    compute_floating_help_bounds, default_expanded_sections_for_context,
};

#[test]
fn regex_quick_reference_examples_compile_against_search_engine() {
    assert_eq!(REGEX_HELP_SECTIONS.len(), 9);
    let mut tested = 0usize;
    let mut ids = BTreeSet::new();
    for section in REGEX_HELP_SECTIONS {
        assert!(
            ids.insert(section.id),
            "duplicate section id {}",
            section.id
        );
        assert!(!section.rows.is_empty());
        for row in section.rows {
            if let Some(pat) = row.test_compile_pattern {
                CompiledRegex::compile(pat, FindMatchMode::Regex, true).unwrap_or_else(|e| {
                    panic!(
                        "pattern `{pat}` in section `{}` failed to compile: {e}",
                        section.id
                    )
                });
                tested += 1;
            }
        }
    }
    assert!(tested >= 32);
}

#[test]
fn regex_help_more_urls_include_locale_and_anchor() {
    assert_eq!(REGEX_HELP_SECTIONS.len(), 9);
    for locale in Locale::ALL {
        let lang = crate::ui::help::help_lang_code(locale);
        for section in REGEX_HELP_SECTIONS {
            let url = format_help_url_with_anchor(REGEX_HELP_ROUTE, section.help_anchor, locale);
            assert!(
                url.starts_with("https://help.rocx.dev/how-to/regular-expressions/?"),
                "unexpected url {url}"
            );
            let expected_suffix = format!("?{lang}#{}", section.help_anchor);
            assert!(
                url.ends_with(&expected_suffix),
                "url `{url}` did not end with `{expected_suffix}`"
            );
        }
    }
}

#[test]
fn regex_help_context_expands_expected_sections() {
    let find_replace = default_expanded_sections_for_context(RegexHelpContext::FindReplace);
    assert!(find_replace.contains("single-characters"));
    assert!(find_replace.contains("substitutions"));
    assert!(!find_replace.contains("form-validation"));

    let quick_find = default_expanded_sections_for_context(RegexHelpContext::QuickFind);
    assert!(quick_find.contains("single-characters"));
    assert!(!quick_find.contains("substitutions"));
    assert!(!quick_find.contains("form-validation"));

    let form_val = default_expanded_sections_for_context(RegexHelpContext::FormValidation);
    assert!(form_val.contains("form-validation"));
}

#[test]
fn regex_help_all_i18n_keys_exist_across_all_locales() {
    assert_eq!(REGEX_HELP_SECTIONS.len(), 9);
    for locale in Locale::ALL {
        let cat = catalog(locale);
        for key in [
            "regexHelp.windowTitle",
            "regexHelp.buttonTooltip",
            "regexHelp.more",
            "regexHelp.colUse",
            "regexHelp.colToMatch",
        ] {
            assert!(cat.get(key).is_some(), "missing `{key}` in {locale:?}");
        }
        for section in REGEX_HELP_SECTIONS {
            assert!(
                cat.get(section.heading_key).is_some(),
                "missing `{}` in {locale:?}",
                section.heading_key
            );
            for row in section.rows {
                assert!(
                    cat.get(row.description_key).is_some(),
                    "missing `{}` in {locale:?}",
                    row.description_key
                );
                if let Some(sk) = row.syntax_key {
                    assert!(cat.get(sk).is_some(), "missing `{sk}` in {locale:?}");
                }
            }
        }
    }
}

#[test]
fn regex_help_floating_bounds_and_gutter_constraints() {
    const {
        assert!(REGEX_HELP_SCROLLBAR_GUTTER_PX >= 16.0);
    }
    let work_area = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1040.0)));

    // Places to the right when room exists.
    let left_dialog = Bounds::new(point(px(200.0), px(120.0)), size(px(560.0), px(480.0)));
    let placed_right = compute_floating_help_bounds(left_dialog, work_area);
    assert_eq!(f32::from(placed_right.origin.x), 772.0);
    assert_eq!(
        f32::from(placed_right.size.width),
        REGEX_HELP_WINDOW_WIDTH_PX
    );
    assert_eq!(
        f32::from(placed_right.size.height),
        REGEX_HELP_WINDOW_HEIGHT_PX
    );

    // Places to the left if right edge would clip off-screen.
    let right_dialog = Bounds::new(point(px(1300.0), px(120.0)), size(px(560.0), px(480.0)));
    let placed_left = compute_floating_help_bounds(right_dialog, work_area);
    assert_eq!(
        f32::from(placed_left.origin.x),
        1300.0 - 12.0 - REGEX_HELP_WINDOW_WIDTH_PX
    );

    // Falls back to centered within small display without clipping.
    let small_area = Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(600.0)));
    let full_dialog = Bounds::new(point(px(50.0), px(50.0)), size(px(700.0), px(500.0)));
    let centered = compute_floating_help_bounds(full_dialog, small_area);
    assert!(f32::from(centered.origin.x) >= 0.0);
    assert!(f32::from(centered.origin.x) + f32::from(centered.size.width) <= 800.0);
    assert!(f32::from(centered.origin.y) + f32::from(centered.size.height) <= 600.0);
}

#[test]
fn regex_help_form_validation_notes_match_store_engine() {
    let rule = FormValidationRule::Regex {
        pattern: r"\d{3}".to_owned(),
        message: None,
    };
    assert!(validate_form_field_value(&rule, false, "123").is_ok());
    // Full-match enforcement: substring match rejects.
    assert!(validate_form_field_value(&rule, false, "1234").is_err());

    // Case-sensitive enforcement.
    let upper = FormValidationRule::Regex {
        pattern: "ABC".to_owned(),
        message: None,
    };
    assert!(validate_form_field_value(&upper, false, "ABC").is_ok());
    assert!(validate_form_field_value(&upper, false, "abc").is_err());
}

#[test]
fn regex_help_initial_focus_and_escape_dismiss_guards() {
    assert!(super::should_claim_initial_window_focus(false));
    assert!(!super::should_claim_initial_window_focus(true));

    let bare_esc = gpui_kit::Keystroke::parse("escape").expect("escape keystroke");
    assert!(super::is_escape_dismiss_keystroke(&bare_esc));

    let ctrl_esc = gpui_kit::Keystroke::parse("ctrl-escape").expect("ctrl-escape keystroke");
    assert!(!super::is_escape_dismiss_keystroke(&ctrl_esc));

    let alt_esc = gpui_kit::Keystroke::parse("alt-escape").expect("alt-escape keystroke");
    assert!(!super::is_escape_dismiss_keystroke(&alt_esc));

    let other = gpui_kit::Keystroke::parse("enter").expect("enter keystroke");
    assert!(!super::is_escape_dismiss_keystroke(&other));
}
