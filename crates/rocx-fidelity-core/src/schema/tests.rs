use std::io::Write;

use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use super::{
    SchemaErrorEntry, SchemaSignatureCount, ValidatorJsonReport, diff_schema_errors,
    diff_validator_reports, validate_odt_bytes,
};

fn make_zip(entries: &[(&str, CompressionMethod, &[u8])]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        for (name, method, data) in entries {
            let opts = SimpleFileOptions::default().compression_method(*method);
            writer.start_file(*name, opts).expect("start zip file");
            writer.write_all(data).expect("write zip data");
        }
        writer.finish().expect("finish zip");
    }
    buf.into_inner()
}

#[test]
fn diff_reports_uses_multiset_and_normalization() {
    let orig = ValidatorJsonReport {
        valid: false,
        error_count: 1,
        errors: vec![SchemaErrorEntry {
            id: "Sch_UnexpectedElementContentExpectingComplex".to_owned(),
            part: "/word/document.xml".to_owned(),
            path: "/w:document/w:body".to_owned(),
            description: "orig".to_owned(),
        }],
        truncated: false,
        signature_counts: vec![SchemaSignatureCount {
            id: "Sch_UnexpectedElementContentExpectingComplex".to_owned(),
            part: "/word/document.xml".to_owned(),
            path: "/w:document/w:body".to_owned(),
            count: 1,
            sample_description: "orig".to_owned(),
        }],
    };
    let rt = ValidatorJsonReport {
        valid: false,
        error_count: 2,
        errors: Vec::new(),
        truncated: true,
        signature_counts: vec![SchemaSignatureCount {
            id: "Sch_InvalidElementContentExpectingComplex".to_owned(),
            part: "/word/document.xml".to_owned(),
            path: "/w:document/w:body".to_owned(),
            count: 2,
            sample_description: "rt".to_owned(),
        }],
    };
    let (new_count, samples, note) = diff_validator_reports(&orig, &rt);
    assert_eq!(new_count, 1);
    assert_eq!(samples.len(), 1);
    assert!(note.is_some());

    let (fallback_count, _) = diff_schema_errors(&orig.errors, &orig.errors);
    assert_eq!(fallback_count, 0);
}

#[test]
fn validate_odt_bytes_accepts_valid_and_flags_bad_container() {
    let valid = make_zip(&[
        (
            "mimetype",
            CompressionMethod::Stored,
            b"application/vnd.oasis.opendocument.text",
        ),
        ("content.xml", CompressionMethod::Deflated, b"<root/>"),
        (
            "META-INF/manifest.xml",
            CompressionMethod::Deflated,
            b"<manifest/>",
        ),
    ]);
    assert!(validate_odt_bytes(&valid).is_empty());

    let invalid = make_zip(&[("content.xml", CompressionMethod::Deflated, b"<broken>")]);
    let errs = validate_odt_bytes(&invalid);
    assert!(errs.iter().any(|e| e.id == "OdfMimetypeNotFirst"));
    assert!(errs.iter().any(|e| e.id == "OdfMalformedXml"));
}
