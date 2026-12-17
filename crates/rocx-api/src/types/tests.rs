use std::path::Path;

use rocx_io::FormatId;
use serde_json::json;

use super::{ConvertFormat, SaveReport};

#[test]
fn convert_format_supports_odt_variants_and_round_trip() {
    assert_eq!(
        ConvertFormat::from_extension("odt"),
        Some(ConvertFormat::Odt)
    );
    assert_eq!(
        ConvertFormat::from_extension(" .ODT "),
        Some(ConvertFormat::Odt)
    );
    assert_eq!(ConvertFormat::from_extension("..odt"), None);
    assert_eq!(
        ConvertFormat::from_path(Path::new("draft.odt")),
        Some(ConvertFormat::Odt)
    );
    assert_eq!(ConvertFormat::Odt.to_format_id(), FormatId::Odt);
    assert_eq!(ConvertFormat::Odt.as_str(), "odt");
    assert_eq!(ConvertFormat::Odt.extension(), "odt");
    assert_eq!(ConvertFormat::Odt.to_string(), "odt");
    assert_eq!(ConvertFormat::Markdown.extension(), "md");
    assert_eq!(ConvertFormat::Markdown.to_string(), "markdown");

    let serialized = serde_json::to_value(ConvertFormat::Odt).expect("serialize ConvertFormat");
    assert_eq!(serialized, json!("odt"));
    let deserialized: ConvertFormat =
        serde_json::from_value(json!("odt")).expect("deserialize ConvertFormat");
    assert_eq!(deserialized, ConvertFormat::Odt);
}

#[test]
fn convert_format_supports_hwpx_variants_and_round_trip() {
    assert_eq!(
        ConvertFormat::from_extension("hwpx"),
        Some(ConvertFormat::Hwpx)
    );
    assert_eq!(
        ConvertFormat::from_extension(" .HWPX "),
        Some(ConvertFormat::Hwpx)
    );
    assert_eq!(ConvertFormat::from_extension("..hwpx"), None);
    assert_eq!(
        ConvertFormat::from_path(Path::new("report.hwpx")),
        Some(ConvertFormat::Hwpx)
    );
    assert_eq!(ConvertFormat::Hwpx.to_format_id(), FormatId::Hwpx);
    assert_eq!(ConvertFormat::Hwpx.as_str(), "hwpx");
    assert_eq!(ConvertFormat::Hwpx.extension(), "hwpx");
    assert_eq!(ConvertFormat::Hwpx.to_string(), "hwpx");

    let serialized = serde_json::to_value(ConvertFormat::Hwpx).expect("serialize Hwpx");
    assert_eq!(serialized, json!("hwpx"));
    let deserialized: ConvertFormat =
        serde_json::from_value(json!("hwpx")).expect("deserialize Hwpx");
    assert_eq!(deserialized, ConvertFormat::Hwpx);
}

#[test]
fn save_report_preserves_odt_and_markdown_sync_fields() {
    let payload = json!({
        "path": "notes.odt",
        "strippedCategories": ["mathEquations"],
        "syncedFromMarkdown": false,
        "syncedFromOdt": true
    });
    let parsed: SaveReport = serde_json::from_value(payload).expect("deserialize SaveReport");
    assert_eq!(parsed.path, Path::new("notes.odt"));
    assert_eq!(parsed.stripped_categories, vec!["mathEquations"]);
    assert!(!parsed.synced_from_markdown);
    assert!(parsed.synced_from_odt);

    let roundtrip = serde_json::to_value(&parsed).expect("serialize SaveReport");
    assert_eq!(roundtrip["syncedFromOdt"], json!(true));
    assert_eq!(roundtrip["syncedFromMarkdown"], json!(false));
    assert_eq!(roundtrip["strippedCategories"], json!(["mathEquations"]));
}
