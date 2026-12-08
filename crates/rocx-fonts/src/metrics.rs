use serde::{Deserialize, Serialize};

/// Calibrated Microsoft Word vertical line-box ratios in em units.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WordLineMetricsOverride {
    /// Baseline / ascender ratio in em units.
    pub ascent_ratio: f64,
    /// Positive descender ratio in em units.
    pub descent_ratio: f64,
    /// Line gap ratio in em units.
    pub line_gap_ratio: f64,
}

impl WordLineMetricsOverride {
    /// Total line height ratio in em units (`ascent_ratio + descent_ratio + line_gap_ratio`).
    #[must_use]
    pub const fn height_ratio(self) -> f64 {
        self.ascent_ratio + self.descent_ratio + self.line_gap_ratio
    }

    /// Baseline offset ratio from line top in em units (`ascent_ratio`).
    #[must_use]
    pub const fn baseline_ratio(self) -> f64 {
        self.ascent_ratio
    }
}

const CENTURY_GOTHIC_400: WordLineMetricsOverride = WordLineMetricsOverride {
    ascent_ratio: 1989.0 / 2048.0, // 0.97119140625
    descent_ratio: 451.0 / 2048.0, // 0.22021484375; sum = 1.19140625
    line_gap_ratio: 0.0,
};

const CENTURY_GOTHIC_700: WordLineMetricsOverride = WordLineMetricsOverride {
    ascent_ratio: 2032.0 / 2048.0, // 0.9921875
    descent_ratio: 451.0 / 2048.0, // 0.22021484375; sum = 1.21240234375
    line_gap_ratio: 0.0,
};

const SEGOE_UI_400: WordLineMetricsOverride = WordLineMetricsOverride {
    ascent_ratio: 2210.0 / 2048.0,
    descent_ratio: 514.0 / 2048.0, // sum = 2724 / 2048
    line_gap_ratio: 0.0,
};

const AUTHORED_AVERAGE_WIDTHS: &[(&str, [u16; 4])] = &[
    ("aptos", [1148, 1202, 1150, 1204]),
    ("arial", [904, 980, 904, 980]),
    ("calibri", [1067, 1098, 1067, 1099]),
    ("calibri light", [1065, 1065, 1067, 1067]),
    ("cambria", [1260, 1228, 1111, 1198]),
    ("century", [951, 951, 951, 951]),
    ("century gothic", [995, 994, 995, 994]),
    ("courier new", [1229, 1229, 1229, 1229]),
    ("times new roman", [821, 874, 823, 844]),
];

const METRIC_TWIN_MAP: &[(&str, &str)] = &[
    ("calibri", "Carlito"),
    ("cambria", "Caladea"),
    ("times new roman", "Liberation Serif"),
    ("arial", "Liberation Sans"),
    ("courier new", "Liberation Mono"),
    ("century gothic", "TeX Gyre Adventor"),
    ("segoe ui", "Selawik"),
];

/// Returns the calibrated Word vertical line-metric override for `family` and `weight`.
///
/// Mirrors `P:\source\docx-editor\packages\fonts\src\family-plans.ts`:
/// - `Century Gothic` uses weight-keyed `400` (`1.19140625`, `0.97119140625`) and `700`
///   (`1.21240234375`, `0.9921875`).
/// - `Segoe UI` / `Selawik` uses `(2724/2048, 2210/2048)`.
#[must_use]
pub fn word_line_metrics_override(family: &str, weight: u16) -> Option<WordLineMetricsOverride> {
    let trimmed = family.trim();
    if trimmed.eq_ignore_ascii_case("century gothic") {
        if weight >= 700 {
            Some(CENTURY_GOTHIC_700)
        } else {
            Some(CENTURY_GOTHIC_400)
        }
    } else if trimmed.eq_ignore_ascii_case("segoe ui") || trimmed.eq_ignore_ascii_case("selawik") {
        Some(SEGOE_UI_400)
    } else {
        None
    }
}

/// Returns the authored regular OS/2 average width (in 2048ths of an em) for known Word
/// families, matching `P:\source\docx-editor\packages\core\src\layout\authored-average-widths.ts`.
#[must_use]
pub fn authored_average_width(family: &str) -> Option<u16> {
    authored_average_width_styled(family, false, false)
}

/// Returns the authored OS/2 average width (in 2048ths of an em) for a Word family and style.
#[must_use]
pub fn authored_average_width_styled(family: &str, bold: bool, italic: bool) -> Option<u16> {
    let trimmed = family.trim();
    let idx = usize::from(bold) + if italic { 2 } else { 0 };
    for &(known, widths) in AUTHORED_AVERAGE_WIDTHS {
        if trimmed.eq_ignore_ascii_case(known) {
            return Some(widths[idx]);
        }
    }
    None
}

/// Returns the bundled metric-compatible substitute family name for a requested Word family.
#[must_use]
pub fn metric_twin_family(requested_family: &str) -> Option<&'static str> {
    let trimmed = requested_family.trim();
    for &(requested, twin) in METRIC_TWIN_MAP {
        if trimmed.eq_ignore_ascii_case(requested) {
            return Some(twin);
        }
    }
    None
}

#[cfg(test)]
mod tests {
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
}
