use super::{
    authored_average_width, authored_average_width_styled, metric_twin_family,
    word_line_metrics_override,
};

#[test]
fn line_metrics_average_widths_and_twin_mappings_handle_known_and_unknown() {
    let reg = word_line_metrics_override("Century Gothic", 400).expect("cg400");
    let bold = word_line_metrics_override("Century Gothic", 700).expect("cg700");
    assert!(bold.ascent_ratio > reg.ascent_ratio);
    assert!(word_line_metrics_override("Segoe UI", 400).is_some());
    assert!(word_line_metrics_override("UnknownFont", 400).is_none());

    let base = authored_average_width("Calibri").expect("calibri");
    let bi = authored_average_width_styled("Calibri", true, true).expect("calibri bi");
    assert!(bi >= base);
    assert_eq!(authored_average_width("MissingFont"), None);

    assert_eq!(metric_twin_family(" Arial "), Some("Liberation Sans"));
    assert_eq!(metric_twin_family("NonexistentFont"), None);
}
