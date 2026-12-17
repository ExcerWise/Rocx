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
