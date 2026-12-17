use super::{Deserialize, Serialize, dotted_placeholder_pattern};

/// Single level specification inside [`MultilevelListSpec`] (`w:lvl`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MultilevelListLevelSpec {
    /// Zero-based level index (`0..=8`).
    pub ilvl: u8,
    /// Starting ordinal (`w:start/@w:val`).
    pub start: u32,
    /// OOXML `ST_NumberFormat` token (`decimal`, `upperRoman`, `lowerLetter`, etc.).
    pub num_fmt: String,
    /// Optional ISO/IEC 29500-1 `w:numFmt/@w:format` string when `num_fmt == "custom"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_format: Option<String>,
    /// Level marker template (`w:lvlText/@w:val`, bounded to `<= 64` characters).
    pub lvl_text: String,
    /// Marker alignment (`left`, `center`, `right`).
    pub lvl_jc: String,
    /// Marker suffix (`tab`, `space`, `nothing`).
    pub suff: String,
    /// Legal numbering flag (`w:isLgl`).
    pub is_lgl: bool,
    /// Optional 1-based parent level trigger (`w:lvlRestart/@w:val`; `0` = never restart).
    pub lvl_restart: Option<u8>,
    /// Optional linked paragraph style (`w:pStyle/@w:val`, e.g. `Heading1..Heading9`).
    pub linked_style_id: Option<String>,
    /// Left indent in non-negative twips (`w:pPr/w:ind/@w:left`).
    pub indent_left_twips: i32,
    /// Hanging indent in non-negative twips (`w:pPr/w:ind/@w:hanging`).
    pub hanging_twips: i32,
}

/// Multilevel or chapter numbering list specification for [`LifecycleOp::DefineMultilevelList`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MultilevelListSpec {
    /// Optional display name (`w:abstractNum/w:name` and numbering style name).
    pub name: Option<String>,
    /// Optional named numbering style ID (`<w:style w:type="numbering" w:styleId="...">` + `w:styleLink`).
    pub style_id: Option<String>,
    /// Level specifications (`1..=9` entries with unique `ilvl` in `0..=8`).
    pub levels: Vec<MultilevelListLevelSpec>,
}

impl MultilevelListSpec {
    /// Constructs a built-in multilevel or chapter numbering preset (`decimalOutline`,
    /// `headingChapter`, `chapterPrefix`, `legal`, `romanAlpha`).
    #[must_use]
    pub fn preset(preset_id: &str) -> Option<Self> {
        match preset_id {
            "decimalOutline" => Some(Self {
                name: Some("Decimal Outline".to_owned()),
                style_id: None,
                levels: (0..9_u8)
                    .map(|ilvl| MultilevelListLevelSpec {
                        ilvl,
                        start: 1,
                        num_fmt: "decimal".to_owned(),
                        custom_format: None,
                        lvl_text: dotted_placeholder_pattern(ilvl),
                        lvl_jc: "left".to_owned(),
                        suff: "tab".to_owned(),
                        is_lgl: false,
                        lvl_restart: None,
                        linked_style_id: None,
                        indent_left_twips: 360 * (i32::from(ilvl) + 1),
                        hanging_twips: 360,
                    })
                    .collect(),
            }),
            "headingChapter" => Some(Self {
                name: Some("Heading Chapter".to_owned()),
                style_id: None,
                levels: (0..9_u8)
                    .map(|ilvl| MultilevelListLevelSpec {
                        ilvl,
                        start: 1,
                        num_fmt: "decimal".to_owned(),
                        custom_format: None,
                        lvl_text: dotted_placeholder_pattern(ilvl),
                        lvl_jc: "left".to_owned(),
                        suff: "space".to_owned(),
                        is_lgl: false,
                        lvl_restart: None,
                        linked_style_id: Some(format!("Heading{}", ilvl + 1)),
                        indent_left_twips: 0,
                        hanging_twips: 0,
                    })
                    .collect(),
            }),
            "chapterPrefix" => Some(Self {
                name: Some("Chapter Prefix".to_owned()),
                style_id: None,
                levels: (0..9_u8)
                    .map(|ilvl| MultilevelListLevelSpec {
                        ilvl,
                        start: 1,
                        num_fmt: "decimal".to_owned(),
                        custom_format: None,
                        lvl_text: if ilvl == 0 {
                            "Chapter %1".to_owned()
                        } else {
                            dotted_placeholder_pattern(ilvl)
                        },
                        lvl_jc: "left".to_owned(),
                        suff: "space".to_owned(),
                        is_lgl: false,
                        lvl_restart: None,
                        linked_style_id: Some(format!("Heading{}", ilvl + 1)),
                        indent_left_twips: 0,
                        hanging_twips: 0,
                    })
                    .collect(),
            }),
            "legal" => Some(Self {
                name: Some("Legal".to_owned()),
                style_id: None,
                levels: (0..9_u8)
                    .map(|ilvl| {
                        let (num_fmt, lvl_text, is_lgl) = match ilvl {
                            0 => ("upperRoman", "Article %1".to_owned(), false),
                            1 => ("decimalZero", "Section %1.%2".to_owned(), true),
                            _ => ("decimal", dotted_placeholder_pattern(ilvl), true),
                        };
                        MultilevelListLevelSpec {
                            ilvl,
                            start: 1,
                            num_fmt: num_fmt.to_owned(),
                            custom_format: None,
                            lvl_text,
                            lvl_jc: "left".to_owned(),
                            suff: "tab".to_owned(),
                            is_lgl,
                            lvl_restart: None,
                            linked_style_id: None,
                            indent_left_twips: 360 * (i32::from(ilvl) + 1),
                            hanging_twips: 360,
                        }
                    })
                    .collect(),
            }),
            "romanAlpha" => {
                const FORMATS: [&str; 9] = [
                    "upperRoman",
                    "upperLetter",
                    "decimal",
                    "lowerLetter",
                    "lowerRoman",
                    "decimal",
                    "lowerLetter",
                    "lowerRoman",
                    "decimal",
                ];
                Some(Self {
                    name: Some("Roman / Alpha".to_owned()),
                    style_id: None,
                    levels: (0..9_u8)
                        .map(|ilvl| {
                            let idx = usize::from(ilvl);
                            let lvl_text = if (5..=7).contains(&ilvl) {
                                format!("(%{})", ilvl + 1)
                            } else {
                                format!("%{}.", ilvl + 1)
                            };
                            MultilevelListLevelSpec {
                                ilvl,
                                start: 1,
                                num_fmt: FORMATS[idx].to_owned(),
                                custom_format: None,
                                lvl_text,
                                lvl_jc: "left".to_owned(),
                                suff: "tab".to_owned(),
                                is_lgl: false,
                                lvl_restart: None,
                                linked_style_id: None,
                                indent_left_twips: 720 * (i32::from(ilvl) + 1),
                                hanging_twips: 360,
                            }
                        })
                        .collect(),
                })
            }
            _ => None,
        }
    }
}

/// Summary of one `<w:num>` / `<w:abstractNum>` definition read from `word/numbering.xml` and `word/styles.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NumberingDefinitionSummary {
    pub num_id: String,
    pub abstract_num_id: String,
    pub name: Option<String>,
    pub style_id: Option<String>,
    pub multi_level_type: Option<String>,
    pub levels: Vec<MultilevelListLevelSpec>,
    pub linked_styles: Vec<(u8, String)>,
}
