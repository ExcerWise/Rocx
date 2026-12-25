use super::{Deserialize, EngineError, Serialize};

/// Pattern matching mode used by Find & Replace (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum FindMatchMode {
    /// Plain literal substring matching (default).
    #[default]
    Literal = 0,
    /// Regular expression matching.
    Regex = 1,
    /// Word-style wildcard pattern matching.
    Wildcard = 2,
}

/// Document search scope for Find & Replace (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum FindScope {
    /// Active story only (default).
    #[default]
    ActiveStory = 0,
    /// All document stories (main body, headers, footers, footnotes, endnotes).
    AllStories = 1,
    /// Comments story only.
    Comments = 2,
    /// All document stories plus comments.
    DocumentAndComments = 3,
}

/// Section line-numbering restart rule (`w:lnNumType/@w:restart`, `1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum LineNumberRestart {
    /// Restart line numbering on each new page (`"newPage"`, default).
    #[default]
    NewPage = 0,
    /// Restart line numbering at each new section (`"newSection"`).
    NewSection = 1,
    /// Continue line numbering continuously from the previous section (`"continuous"`).
    Continuous = 2,
}

impl LineNumberRestart {
    /// Returns the OOXML `w:lnNumType/@w:restart` attribute token.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::NewPage => "newPage",
            Self::NewSection => "newSection",
            Self::Continuous => "continuous",
        }
    }

    /// Parses an OOXML `w:lnNumType/@w:restart` token into a [`LineNumberRestart`].
    #[must_use]
    pub fn from_wml_str(val: &str) -> Option<Self> {
        match val {
            "newPage" => Some(Self::NewPage),
            "newSection" => Some(Self::NewSection),
            "continuous" => Some(Self::Continuous),
            _ => None,
        }
    }
}

/// Section line numbering configuration (`w:sectPr/w:lnNumType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LineNumberingSpec {
    /// Line increment at which numbers are displayed (`1..=100`, default `1`).
    pub count_by: u16,
    /// Starting line number (`1..=32_767`, default `1`).
    pub start: u32,
    /// Optional distance from text to line numbers in twips (`0..=14_400`).
    pub distance_twips: Option<i32>,
    /// Page/section/continuous restart rule.
    pub restart: LineNumberRestart,
}

impl LineNumberingSpec {
    /// Minimum allowed line-number display increment.
    pub const MIN_COUNT_BY: u16 = 1;
    /// Maximum allowed line-number display increment.
    pub const MAX_COUNT_BY: u16 = 100;
    /// Minimum allowed starting line number.
    pub const MIN_START: u32 = 1;
    /// Maximum allowed starting line number.
    pub const MAX_START: u32 = 32_767;
    /// Maximum allowed distance between text and line numbers in twips (`10 inches`).
    pub const MAX_DISTANCE_TWIPS: i32 = 14_400;

    /// Validates line numbering bounds.
    pub fn validate(&self) -> Result<(), EngineError> {
        if !(Self::MIN_COUNT_BY..=Self::MAX_COUNT_BY).contains(&self.count_by) {
            return Err(EngineError::InvalidDimension(format!(
                "line numbering count_by {} must be in {}..={}",
                self.count_by,
                Self::MIN_COUNT_BY,
                Self::MAX_COUNT_BY
            )));
        }
        if !(Self::MIN_START..=Self::MAX_START).contains(&self.start) {
            return Err(EngineError::InvalidDimension(format!(
                "line numbering start {} must be in {}..={}",
                self.start,
                Self::MIN_START,
                Self::MAX_START
            )));
        }
        if let Some(distance) = self.distance_twips
            && !(0..=Self::MAX_DISTANCE_TWIPS).contains(&distance)
        {
            return Err(EngineError::InvalidDimension(format!(
                "line numbering distance {distance} twips must be in 0..={}",
                Self::MAX_DISTANCE_TWIPS
            )));
        }
        Ok(())
    }
}

impl Default for LineNumberingSpec {
    fn default() -> Self {
        Self {
            count_by: Self::MIN_COUNT_BY,
            start: Self::MIN_START,
            distance_twips: None,
            restart: LineNumberRestart::NewPage,
        }
    }
}

/// Supported bibliographic citation and reference formatting styles (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum CitationStyle {
    /// American Psychological Association style (default).
    #[default]
    Apa = 0,
    /// Modern Language Association style.
    Mla = 1,
    /// Chicago Manual of Style.
    Chicago = 2,
    /// Institute of Electrical and Electronics Engineers style.
    Ieee = 3,
    /// Harvard author-date style.
    Harvard = 4,
    /// ISO 690 international standard style.
    Iso690 = 5,
}

impl CitationStyle {
    /// Returns the canonical identifier string for this citation style.
    #[must_use]
    pub const fn as_id_str(self) -> &'static str {
        match self {
            Self::Apa => "apa",
            Self::Mla => "mla",
            Self::Chicago => "chicago",
            Self::Ieee => "ieee",
            Self::Harvard => "harvard",
            Self::Iso690 => "iso690",
        }
    }

    /// Parses a citation style identifier string (case-insensitive).
    #[must_use]
    pub fn from_id_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "apa" => Some(Self::Apa),
            "mla" => Some(Self::Mla),
            "chicago" => Some(Self::Chicago),
            "ieee" => Some(Self::Ieee),
            "harvard" => Some(Self::Harvard),
            "iso690" | "iso-690" => Some(Self::Iso690),
            _ => None,
        }
    }

    /// Returns the human-readable display name of this citation style.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Apa => "APA",
            Self::Mla => "MLA",
            Self::Chicago => "Chicago",
            Self::Ieee => "IEEE",
            Self::Harvard => "Harvard",
            Self::Iso690 => "ISO 690",
        }
    }
}

/// Column value interpretation used when sorting table rows (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum TableSortType {
    /// Lexicographical case-folded text sort (default).
    #[default]
    Text = 0,
    /// Numeric value sort.
    Number = 1,
    /// Calendar date sort.
    Date = 2,
}

/// Sort ordering direction for table row sorting (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum TableSortDirection {
    /// Ascending order (`A` to `Z`, smallest to largest, default).
    #[default]
    Ascending = 0,
    /// Descending order (`Z` to `A`, largest to smallest).
    Descending = 1,
}

/// Delimiter used when converting plain text paragraphs into table columns.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum TextTableSeparator {
    /// Tab character delimiter (`\t`, default).
    #[default]
    Tab,
    /// Comma character delimiter (`,`).
    Comma,
    /// Paragraph break delimiter (single-column table).
    Paragraph,
    /// Custom non-control delimiter character.
    Other(char),
}

impl TextTableSeparator {
    /// Validates that a custom separator is not an ASCII or Unicode control character.
    pub fn validate(&self) -> Result<(), EngineError> {
        if let Self::Other(ch) = *self
            && (('\0'..='\x1f').contains(&ch) || ch.is_control())
        {
            return Err(EngineError::InvalidIdentifier(format!(
                "text-to-table separator U+{:04X} cannot be a control character",
                ch as u32
            )));
        }
        Ok(())
    }
}

/// Token-based algorithm used to count words across visible document text (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum WordCountMethod {
    /// Unicode Standard Annex #29 word boundaries (Rocx default).
    #[default]
    Uax29 = 0,
    /// Microsoft Word-compatible token and East Asian character counting.
    MicrosoftWord = 1,
    /// LibreOffice Writer / hyphen-joined Unicode word counting.
    LibreOfficeWriter = 2,
    /// Strict Unicode whitespace-delimited splitting (`wc -w`).
    Whitespace = 3,
    /// UAX #29 words containing at least one alphabetic letter (excludes standalone numbers).
    AlphabeticOnly = 4,
}

impl WordCountMethod {
    /// All supported word counting methods in display order.
    pub const ALL: [Self; 5] = [
        Self::Uax29,
        Self::MicrosoftWord,
        Self::LibreOfficeWriter,
        Self::Whitespace,
        Self::AlphabeticOnly,
    ];

    /// Returns the canonical camelCase identifier for serialization and commands.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Uax29 => "uax29",
            Self::MicrosoftWord => "microsoftWord",
            Self::LibreOfficeWriter => "libreOfficeWriter",
            Self::Whitespace => "whitespace",
            Self::AlphabeticOnly => "alphabeticOnly",
        }
    }

    /// Parses a canonical camelCase word count method identifier.
    #[must_use]
    pub fn parse_str(val: &str) -> Option<Self> {
        match val.trim() {
            "uax29" => Some(Self::Uax29),
            "microsoftWord" => Some(Self::MicrosoftWord),
            "libreOfficeWriter" => Some(Self::LibreOfficeWriter),
            "whitespace" => Some(Self::Whitespace),
            "alphabeticOnly" => Some(Self::AlphabeticOnly),
            _ => None,
        }
    }
}
