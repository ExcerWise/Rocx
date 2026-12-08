use serde::{Deserialize, Serialize};

use crate::errors::EngineError;

const TWIPS_PER_POINT: f64 = 20.0;
const HALF_POINTS_PER_POINT: f64 = 2.0;
const EMU_PER_POINT: f64 = 12_700.0;
const PERCENTAGE1000_SCALE: f64 = 100_000.0;
const ANGLE60K_PER_DEGREE: f64 = 60_000.0;

/// Word twips (`1/20` of a point, `1/1440` of an inch).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct Twips(pub i32);

impl Twips {
    /// Converts twips to typographic points.
    #[must_use]
    pub fn to_points(self) -> Points {
        Points(f64::from(self.0) / TWIPS_PER_POINT)
    }
}

/// Word half-points (`1/2` of a point, e.g. `24` = `12 pt`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct HalfPoints(pub u32);

impl HalfPoints {
    /// Converts half-points to typographic points.
    #[must_use]
    pub fn to_points(self) -> Points {
        Points(f64::from(self.0) / HALF_POINTS_PER_POINT)
    }
}

/// DrawingML English Metric Units (`914_400` per inch, `12_700` per point).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct Emu(pub i64);

impl Emu {
    /// Converts EMUs to typographic points.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn to_points(self) -> Points {
        Points(self.0 as f64 / EMU_PER_POINT)
    }
}

/// OOXML percentage in `1/1000` of a percent (`100_000` = `100%` = `1.0`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct Percentage1000(pub i32);

impl Percentage1000 {
    /// Converts `1/1000`-percent units to a fractional multiplier (`50_000` -> `0.5`).
    #[must_use]
    pub fn to_fraction(self) -> f64 {
        f64::from(self.0) / PERCENTAGE1000_SCALE
    }
}

/// DrawingML angle in `1/60_000` of a degree (`5_400_000` = `90.0` degrees).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct Angle60k(pub i32);

impl Angle60k {
    /// Converts `1/60_000`-degree units to degrees.
    #[must_use]
    pub fn to_degrees(self) -> f64 {
        f64::from(self.0) / ANGLE60K_PER_DEGREE
    }
}

/// Guaranteed-finite typographic points (`1/72` inch).
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default, Serialize, Deserialize)]
#[serde(try_from = "f64")]
pub struct Points(f64);

impl Points {
    /// Constructs a `Points` value after verifying the input is finite.
    pub fn new_finite(value: f64) -> Result<Self, EngineError> {
        if value.is_finite() {
            Ok(Self(value))
        } else {
            Err(EngineError::InvalidDimension(format!(
                "non-finite points value: {value}"
            )))
        }
    }

    /// Returns the underlying finite point value.
    #[must_use]
    pub const fn value(self) -> f64 {
        self.0
    }
}

impl TryFrom<f64> for Points {
    type Error = EngineError;

    fn try_from(value: f64) -> Result<Self, Self::Error> {
        Self::new_finite(value)
    }
}

/// Page dimensions in twips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PageSize {
    /// Page width in twips.
    pub width: Twips,
    /// Page height in twips.
    pub height: Twips,
}

impl PageSize {
    /// US Letter (`8.5 x 11 in`, `12_240 x 15_840` twips).
    pub const LETTER: Self = Self {
        width: Twips(12_240),
        height: Twips(15_840),
    };

    /// ISO A4 (`210 x 297 mm`, `11_906 x 16_838` twips).
    pub const A4: Self = Self {
        width: Twips(11_906),
        height: Twips(16_838),
    };

    /// Converts the page dimensions into a `kurbo::Size` in typographic points.
    #[must_use]
    pub fn to_kurbo_size(self) -> kurbo::Size {
        kurbo::Size::new(
            self.width.to_points().value(),
            self.height.to_points().value(),
        )
    }
}

impl Default for PageSize {
    fn default() -> Self {
        Self::LETTER
    }
}

/// Page margins in twips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PageMargins {
    /// Top margin in twips.
    pub top: Twips,
    /// Right margin in twips.
    pub right: Twips,
    /// Bottom margin in twips.
    pub bottom: Twips,
    /// Left margin in twips.
    pub left: Twips,
}

impl PageMargins {
    /// Standard Word `1 in` (`1_440` twips) margins on all four sides.
    pub const STANDARD_1_INCH: Self = Self {
        top: Twips(1440),
        right: Twips(1440),
        bottom: Twips(1440),
        left: Twips(1440),
    };
}

impl Default for PageMargins {
    fn default() -> Self {
        Self::STANDARD_1_INCH
    }
}

#[cfg(test)]
mod tests {
    use super::{Angle60k, Emu, HalfPoints, PageMargins, PageSize, Percentage1000, Points, Twips};
    use crate::errors::EngineError;

    #[test]
    fn converts_word_units_accurately() {
        assert!((Twips(1440).to_points().value() - 72.0).abs() < 1e-9);
        assert!((Emu(914_400).to_points().value() - 72.0).abs() < 1e-9);
        assert!((HalfPoints(24).to_points().value() - 12.0).abs() < 1e-9);
        assert!((Percentage1000(50_000).to_fraction() - 0.5).abs() < 1e-9);
        assert!((Angle60k(5_400_000).to_degrees() - 90.0).abs() < 1e-9);
        assert_eq!(PageSize::LETTER.width, Twips(12_240));
        assert_eq!(PageSize::LETTER.height, Twips(15_840));
        assert_eq!(PageSize::A4.width, Twips(11_906));
        assert_eq!(PageSize::A4.height, Twips(16_838));
        assert_eq!(
            PageSize::LETTER.to_kurbo_size(),
            kurbo::Size::new(612.0, 792.0)
        );
        assert_eq!(PageMargins::default(), PageMargins::STANDARD_1_INCH);
    }

    #[test]
    fn rejects_non_finite_points() {
        assert!(matches!(
            Points::new_finite(f64::NAN),
            Err(EngineError::InvalidDimension(_))
        ));
        assert!(matches!(
            Points::new_finite(f64::INFINITY),
            Err(EngineError::InvalidDimension(_))
        ));
        assert!(matches!(
            Points::new_finite(f64::NEG_INFINITY),
            Err(EngineError::InvalidDimension(_))
        ));
        assert_eq!(Points::new_finite(12.5).expect("finite").value(), 12.5);
    }

    #[test]
    fn deserialize_enforces_finite_points() {
        use serde::Deserialize;
        use serde::de::IntoDeserializer;
        use serde::de::value::Error as DeError;

        let valid: serde::de::value::F64Deserializer<DeError> = 14.0.into_deserializer();
        assert_eq!(Points::deserialize(valid).expect("finite").value(), 14.0);

        for non_finite in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let de: serde::de::value::F64Deserializer<DeError> = non_finite.into_deserializer();
            assert!(Points::deserialize(de).is_err());
        }
    }
}
