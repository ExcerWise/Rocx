use super::classify;

#[test]
fn distinguishes_tests_data_and_module_roots() {
    assert_eq!(classify("src/chart/tests.rs", ""), ("tests", Some(1000)));
    assert_eq!(classify("tests/suite/mod.rs", ""), ("tests", Some(1000)));
    assert_eq!(classify("src/chart/mod.rs", ""), ("module", Some(300)));
    assert_eq!(classify("src/chart.rs", ""), ("production", Some(1000)));
    assert_eq!(classify("src/data.rs", "// @generated"), ("data", None));
}
