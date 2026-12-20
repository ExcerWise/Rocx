//! Country-specific postal syntax.
use serde::{Deserialize, Serialize};
/// EU countries identified by ISO 3166-1 alpha-2 codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[allow(missing_docs)]
pub enum PostalCountry {
    AT,
    BE,
    BG,
    HR,
    CY,
    CZ,
    DK,
    EE,
    FI,
    FR,
    DE,
    GR,
    HU,
    IE,
    IT,
    LV,
    LT,
    LU,
    MT,
    NL,
    PL,
    PT,
    RO,
    SK,
    SI,
    ES,
    SE,
}
impl PostalCountry {
    /// Supported countries in display order.
    pub const ALL: [Self; 27] = [
        Self::AT,
        Self::BE,
        Self::BG,
        Self::HR,
        Self::CY,
        Self::CZ,
        Self::DK,
        Self::EE,
        Self::FI,
        Self::FR,
        Self::DE,
        Self::GR,
        Self::HU,
        Self::IE,
        Self::IT,
        Self::LV,
        Self::LT,
        Self::LU,
        Self::MT,
        Self::NL,
        Self::PL,
        Self::PT,
        Self::RO,
        Self::SK,
        Self::SI,
        Self::ES,
        Self::SE,
    ];
    /// Stable code, display name, mask and example.
    pub fn details(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::AT => ("AT", "Austria", "9999", "1010"),
            Self::BE => ("BE", "Belgium", "9999", "1000"),
            Self::BG => ("BG", "Bulgaria", "9999", "1000"),
            Self::HR => ("HR", "Croatia", "99999", "10000"),
            Self::CY => ("CY", "Cyprus", "9999", "1010"),
            Self::CZ => ("CZ", "Czechia", "999 99", "110 00"),
            Self::DK => ("DK", "Denmark", "9999", "1050"),
            Self::EE => ("EE", "Estonia", "99999", "10111"),
            Self::FI => ("FI", "Finland", "99999", "00100"),
            Self::FR => ("FR", "France", "99999", "75001"),
            Self::DE => ("DE", "Germany", "99999", "10115"),
            Self::GR => ("GR", "Greece", "999 99", "105 58"),
            Self::HU => ("HU", "Hungary", "9999", "1011"),
            Self::IE => ("IE", "Ireland", "L99 XXXX", "D02 X285"),
            Self::IT => ("IT", "Italy", "99999", "00100"),
            Self::LV => ("LV", "Latvia", "9999", "1050"),
            Self::LT => ("LT", "Lithuania", "99999", "01100"),
            Self::LU => ("LU", "Luxembourg", "9999", "1234"),
            Self::MT => ("MT", "Malta", "AAA 9999", "VLT 1111"),
            Self::NL => ("NL", "Netherlands", "9999 AA", "1012 AB"),
            Self::PL => ("PL", "Poland", "99-999", "00-001"),
            Self::PT => ("PT", "Portugal", "9999-999", "1000-001"),
            Self::RO => ("RO", "Romania", "999999", "010011"),
            Self::SK => ("SK", "Slovakia", "999 99", "811 01"),
            Self::SI => ("SI", "Slovenia", "9999", "1000"),
            Self::ES => ("ES", "Spain", "99999", "28001"),
            Self::SE => ("SE", "Sweden", "999 99", "111 22"),
        }
    }
    /// Parse the stored code.
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|c| c.details().0.eq_ignore_ascii_case(code))
    }
    // Accept the domestic digits as well as an explicit postal prefix.
    fn prefix(self) -> Option<&'static str> {
        match self {
            Self::LT => Some("LT"),
            Self::LV => Some("LV"),
            Self::LU => Some("L"),
            _ => None,
        }
    }

    /// Format incomplete or pasted input without dropping extra characters.
    pub fn format(self, value: &str) -> String {
        self.format_insert("", value, None)
    }

    /// Format an insertion after the given field prefix. Keep a separator
    /// already present immediately after the replaced range.
    pub fn format_insert(self, before: &str, value: &str, next: Option<char>) -> String {
        let mut s = value.to_ascii_uppercase();
        let mut split = self
            .details()
            .2
            .char_indices()
            .find(|(_, c)| matches!(c, ' ' | '-'));
        if let Some(prefix) = self.prefix()
            && before.len() <= prefix.len()
            && let Some(rest) = prefix.get(before.len()..)
            && prefix[..before.len()].eq_ignore_ascii_case(before)
            && s.starts_with(rest)
        {
            split = Some((prefix.len(), '-'));
        }
        if let Some((at, ch)) = split
            && let Some(i) = at.checked_sub(before.len())
            && s.len() > i
            && next != Some(ch)
            && s.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            s.insert(i, ch);
        }
        s
    }
    /// Check syntax only, including compact user input.
    pub fn accepts(self, value: &str) -> bool {
        if !value.is_ascii() || value.len() > 8 {
            return false;
        }
        let formatted = self.format(value);
        let s = self
            .prefix()
            .and_then(|prefix| formatted.strip_prefix(prefix)?.strip_prefix('-'))
            .unwrap_or(&formatted);
        let mask = self.details().2;
        if s.len() != mask.len() {
            return false;
        }
        let irish = |b| b"ACDEFHKNPRTVWXY".contains(&b);
        if self == Self::NL && (s.starts_with('0') || matches!(&s[5..], "SA" | "SD" | "SS")) {
            return false;
        }
        if self == Self::ES && !("01"..="52").contains(&&s[..2]) {
            return false;
        }
        mask.bytes()
            .zip(s.bytes())
            .enumerate()
            .all(|(i, (m, b))| match m {
                b'9' => b.is_ascii_digit() || (self == Self::IE && i == 2 && s.starts_with("D6W")),
                b'A' => b.is_ascii_uppercase(),
                b'L' => irish(b),
                b'X' => irish(b) || b.is_ascii_digit(),
                _ => m == b,
            })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn eu_postal_formats() {
        for c in PostalCountry::ALL {
            let (id, _, _, example) = c.details();
            assert_eq!(PostalCountry::parse(id), Some(c));
            let raw = example.replace([' ', '-'], "").to_lowercase();
            assert_eq!(c.format(&raw), example);
            assert!(c.accepts(example) && c.accepts(&raw));
            assert!(!c.accepts(&raw[1..]) && !c.accepts(&format!("{raw}1")));
        }
        use PostalCountry::*;
        assert!(IE.accepts("d6w1234"));
        for (c, raw, expected) in [
            (LV, "lv1050", "LV-1050"),
            (LT, "lt01100", "LT-01100"),
            (LU, "l1234", "L-1234"),
        ] {
            assert_eq!(c.format(raw), expected);
            assert!(c.accepts(expected));
        }
        assert_eq!(PT.format_insert("1000", "1", None), "-1");
        assert_eq!(PT.format_insert("100", "0", Some('-')), "0");
        assert_eq!(NL.format_insert("1012", "ab", None), " AB");
        for (c, bad) in [
            (IE, "D02 B123"),
            (NL, "0123 AB"),
            (MT, "VL1 1111"),
            (PT, "1000 001"),
            (PL, "000-01"),
            (ES, "99000"),
        ] {
            assert!(!c.accepts(bad));
        }
    }
}
