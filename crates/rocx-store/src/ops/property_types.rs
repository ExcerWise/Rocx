use super::{BTreeMap, Deserialize, Serialize};

/// Canonical WordprocessingML direct child property entry (`<w:{local_name} w:...="..."/>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OoxmlProperty {
    /// Local element name inside `w:rPr` or `w:pPr` (without `w:` prefix).
    pub local_name: String,
    /// `w:` attributes carried on the child element.
    pub attributes: BTreeMap<String, String>,
}

impl OoxmlProperty {
    /// Constructs a flag property element with no attributes (for example `<w:b/>`).
    #[must_use]
    pub fn flag(local_name: impl Into<String>) -> Self {
        Self {
            local_name: local_name.into(),
            attributes: BTreeMap::new(),
        }
    }

    /// Constructs a property element with a single `w:val` attribute.
    #[must_use]
    pub fn val(local_name: impl Into<String>, value: impl Into<String>) -> Self {
        let mut attributes = BTreeMap::new();
        attributes.insert("val".to_owned(), value.into());
        Self {
            local_name: local_name.into(),
            attributes,
        }
    }

    /// Constructs a property element with explicit `w:` attributes.
    #[must_use]
    pub fn with_attrs<I, K, V>(local_name: impl Into<String>, attrs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        let attributes = attrs
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        Self {
            local_name: local_name.into(),
            attributes,
        }
    }
}

/// Tab stop alignment (`ST_TabJc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TabAlignment {
    /// Left-aligned tab stop.
    #[default]
    Left,
    /// Center-aligned tab stop.
    Center,
    /// Right-aligned tab stop.
    Right,
    /// Decimal-aligned tab stop.
    Decimal,
    /// Bar tab stop.
    Bar,
    /// List/numbering tab stop.
    Num,
    /// Clear inherited tab stop.
    Clear,
}

impl TabAlignment {
    /// Returns the OOXML `w:val` token for this tab alignment.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
            Self::Decimal => "decimal",
            Self::Bar => "bar",
            Self::Num => "num",
            Self::Clear => "clear",
        }
    }

    /// Parses an OOXML `w:val` token into a [`TabAlignment`].
    #[must_use]
    pub fn from_wml_str(raw: &str) -> Option<Self> {
        match raw {
            "left" | "start" => Some(Self::Left),
            "center" => Some(Self::Center),
            "right" | "end" => Some(Self::Right),
            "decimal" => Some(Self::Decimal),
            "bar" => Some(Self::Bar),
            "num" => Some(Self::Num),
            "clear" => Some(Self::Clear),
            _ => None,
        }
    }
}

/// Tab stop leader fill character (`ST_TabTlc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TabLeader {
    /// No leader fill.
    #[default]
    None,
    /// Dotted leader.
    Dot,
    /// Hyphen leader.
    Hyphen,
    /// Underscore leader.
    Underscore,
    /// Heavy underscore leader.
    Heavy,
    /// Middle-dot leader.
    MiddleDot,
}

impl TabLeader {
    /// Returns the OOXML `w:leader` token for this leader style.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Dot => "dot",
            Self::Hyphen => "hyphen",
            Self::Underscore => "underscore",
            Self::Heavy => "heavy",
            Self::MiddleDot => "middleDot",
        }
    }

    /// Parses an OOXML `w:leader` token into a [`TabLeader`].
    #[must_use]
    pub fn from_wml_str(raw: &str) -> Option<Self> {
        match raw {
            "none" => Some(Self::None),
            "dot" => Some(Self::Dot),
            "hyphen" => Some(Self::Hyphen),
            "underscore" => Some(Self::Underscore),
            "heavy" => Some(Self::Heavy),
            "middleDot" => Some(Self::MiddleDot),
            _ => None,
        }
    }
}

/// One paragraph custom tab stop definition (`w:tab`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TabStopWrite {
    /// Tab position relative to paragraph margin in twips.
    pub position_twips: i32,
    /// Alignment mode.
    pub alignment: TabAlignment,
    /// Leader fill style.
    pub leader: TabLeader,
}

/// One edge of `CT_PBdr` (`w:pBdr`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BorderEdgeName {
    /// Top border edge.
    Top,
    /// Left border edge.
    Left,
    /// Bottom border edge.
    Bottom,
    /// Right border edge.
    Right,
    /// Border between consecutive identically formatted paragraphs.
    Between,
    /// Margin bar border edge.
    Bar,
}

impl BorderEdgeName {
    /// Canonical `CT_PBdr` child order.
    pub const ALL: [Self; 6] = [
        Self::Top,
        Self::Left,
        Self::Bottom,
        Self::Right,
        Self::Between,
        Self::Bar,
    ];

    /// Returns the WML element local name for this edge.
    #[must_use]
    pub const fn as_wml_local(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Left => "left",
            Self::Bottom => "bottom",
            Self::Right => "right",
            Self::Between => "between",
            Self::Bar => "bar",
        }
    }
}

/// One edge write for paragraph or table borders (`CT_Border`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BorderEdgeWrite {
    /// Border edge side.
    pub edge: BorderEdgeName,
    /// `w:val` border pattern (for example `single`, `double`, `none`).
    pub val: String,
    /// Optional width in eighths of a point (`w:sz`).
    pub size_eighths_pt: Option<u32>,
    /// Optional spacing offset in points (`w:space`).
    pub space_pt: Option<u32>,
    /// Optional `w:color` hex RGB or `auto`.
    pub color: Option<String>,
    /// Optional `w:themeColor`.
    pub theme_color: Option<String>,
    /// Optional `w:themeTint`.
    pub theme_tint: Option<String>,
    /// Optional `w:themeShade`.
    pub theme_shade: Option<String>,
    /// Optional `w:shadow` flag.
    pub shadow: Option<bool>,
    /// Optional `w:frame` flag.
    pub frame: Option<bool>,
}

impl BorderEdgeWrite {
    /// Constructs a border edge write with required edge and `w:val` style.
    #[must_use]
    pub fn new(edge: BorderEdgeName, val: impl Into<String>) -> Self {
        Self {
            edge,
            val: val.into(),
            size_eighths_pt: None,
            space_pt: None,
            color: None,
            theme_color: None,
            theme_tint: None,
            theme_shade: None,
            shadow: None,
            frame: None,
        }
    }
}

/// Numbering list definition kind created when `word/numbering.xml` needs a new list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ListKind {
    /// Bulleted list cycling standard Word bullet glyphs.
    #[default]
    Bullet,
    /// Numbered list cycling `decimal`, `lowerLetter`, `lowerRoman`.
    Ordered,
}

/// Page orientation (`ST_PageOrientation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PageOrientation {
    /// Vertical page orientation.
    Portrait,
    /// Horizontal page orientation.
    Landscape,
}

impl PageOrientation {
    /// Returns the OOXML `w:orient` attribute value.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Portrait => "portrait",
            Self::Landscape => "landscape",
        }
    }
}

/// Section break start behavior (`ST_SectionMark`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SectionBreakType {
    /// Next page break (`w:type` omitted).
    NextPage,
    /// Continuous section break (`w:type w:val="continuous"`).
    Continuous,
    /// Next odd-numbered page (`w:type w:val="oddPage"`).
    OddPage,
    /// Next even-numbered page (`w:type w:val="evenPage"`).
    EvenPage,
}

impl SectionBreakType {
    /// Returns the `w:val` value for explicit break marks, or `None` for `NextPage`.
    #[must_use]
    pub const fn as_wml_str(self) -> Option<&'static str> {
        match self {
            Self::NextPage => None,
            Self::Continuous => Some("continuous"),
            Self::OddPage => Some("oddPage"),
            Self::EvenPage => Some("evenPage"),
        }
    }
}

/// Granular semantic impact published by a committed transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ImpactClass {
    /// Local text change within one paragraph.
    TextLocal = 0,
    /// Formatting/property change within one paragraph.
    ParagraphLocal = 1,
    /// Block-level split/join/delete/story change affecting layout flow.
    FlowStructural = 2,
    /// Global change (section geometry, shared parts, header/footer/notes).
    Global = 3,
}
