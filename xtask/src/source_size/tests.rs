use super::{FileSize, classify, report_to_writer};

#[test]
fn distinguishes_tests_data_and_module_roots() {
    assert_eq!(classify("src/chart/tests.rs", ""), ("tests", Some(1000)));
    assert_eq!(classify("tests/suite/mod.rs", ""), ("tests", Some(1000)));
    assert_eq!(classify("src/chart/mod.rs", ""), ("module", Some(300)));
    assert_eq!(classify("src/chart.rs", ""), ("production", Some(1000)));
    assert_eq!(classify("src/data.rs", "// @generated"), ("data", None));
    assert_eq!(
        classify("crates/rocx-commands/src/slots/registry.rs", ""),
        ("data", None)
    );
    assert_eq!(classify("foo_tests.rs", ""), ("tests", Some(1000)));

    assert!(
        FileSize {
            path: "a.rs".to_owned(),
            category: "production",
            lines: 10,
            limit: Some(1000),
            inline_tests: true,
        }
        .needs_review()
    );
    assert!(
        FileSize {
            path: "b.rs".to_owned(),
            category: "module",
            lines: 301,
            limit: Some(300),
            inline_tests: false,
        }
        .needs_review()
    );
    assert!(
        !FileSize {
            path: "c.rs".to_owned(),
            category: "data",
            lines: 5000,
            limit: None,
            inline_tests: false,
        }
        .needs_review()
    );

    let mut text_buf = Vec::new();
    report_to_writer(false, &mut text_buf).expect("source-size text report");
    assert!(String::from_utf8(text_buf).unwrap().contains("production"));

    let mut json_buf = Vec::new();
    report_to_writer(true, &mut json_buf).expect("source-size json report");
    assert!(json_buf.starts_with(b"["));
}
