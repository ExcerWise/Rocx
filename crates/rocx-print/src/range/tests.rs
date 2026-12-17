use crate::{
    MAX_COPIES, MAX_PRINT_PAGES, MAX_SPEC_CHARS, PrintError, PrintJobConfig, PrintParity,
    build_print_plan, parse_page_range,
};

#[test]
fn parses_word_page_ranges_and_collation() {
    assert_eq!(
        parse_page_range("1-3, 5, 8-", 10).unwrap(),
        vec![0, 1, 2, 4, 7, 8, 9]
    );
    let cfg = PrintJobConfig {
        range_spec: Some("1-2".into()),
        parity: PrintParity::All,
        copies: 2,
        collate: true,
    };
    assert_eq!(build_print_plan(&cfg, 5).unwrap(), vec![0, 1, 0, 1]);
    let uncollated = PrintJobConfig {
        collate: false,
        ..cfg
    };
    assert_eq!(build_print_plan(&uncollated, 5).unwrap(), vec![0, 0, 1, 1]);
}

#[test]
fn filters_odd_and_even_parity_after_page_selection() {
    let odd_all = PrintJobConfig {
        range_spec: None,
        parity: PrintParity::OddOnly,
        copies: 1,
        collate: true,
    };
    assert_eq!(build_print_plan(&odd_all, 6).unwrap(), vec![0, 2, 4]);

    let even_all = PrintJobConfig {
        range_spec: None,
        parity: PrintParity::EvenOnly,
        copies: 1,
        collate: true,
    };
    assert_eq!(build_print_plan(&even_all, 6).unwrap(), vec![1, 3, 5]);

    let odd_range = PrintJobConfig {
        range_spec: Some("2-5".into()),
        parity: PrintParity::OddOnly,
        copies: 2,
        collate: true,
    };
    assert_eq!(build_print_plan(&odd_range, 6).unwrap(), vec![2, 4, 2, 4]);

    let empty_parity = PrintJobConfig {
        range_spec: Some("2, 4".into()),
        parity: PrintParity::OddOnly,
        copies: 1,
        collate: true,
    };
    assert!(matches!(
        build_print_plan(&empty_parity, 6),
        Err(PrintError::InvalidRange(_))
    ));

    let single_even = PrintJobConfig {
        range_spec: None,
        parity: PrintParity::EvenOnly,
        copies: 1,
        collate: true,
    };
    assert!(matches!(
        build_print_plan(&single_even, 1),
        Err(PrintError::InvalidRange(_))
    ));
}

#[test]
fn rejects_hostile_print_ranges_and_copy_bombs() {
    assert_eq!(MAX_SPEC_CHARS, 500);
    assert_eq!(MAX_COPIES, 999);
    assert_eq!(MAX_PRINT_PAGES, 5000);

    assert!(parse_page_range(&"1,".repeat(300), 10).is_err());
    assert!(parse_page_range("5-2", 10).is_err());
    assert!(parse_page_range("0", 10).is_err());
    assert!(parse_page_range("11", 10).is_err());
    assert!(parse_page_range("", 10).is_err());
    assert!(parse_page_range("-3", 10).is_err());
    assert!(parse_page_range("1-2-3", 10).is_err());
    assert!(parse_page_range("+1", 10).is_err());
    assert!(parse_page_range("1, , 2", 10).is_err());
    assert!(parse_page_range("1", 0).is_err());
    assert!(matches!(
        parse_page_range("1-5001", 6000),
        Err(PrintError::TooManyPages(5001))
    ));

    let zero_copies = PrintJobConfig {
        range_spec: None,
        parity: PrintParity::All,
        copies: 0,
        collate: true,
    };
    assert!(build_print_plan(&zero_copies, 10).is_err());

    let zero_pages = PrintJobConfig {
        range_spec: None,
        parity: PrintParity::All,
        copies: 1,
        collate: true,
    };
    assert!(matches!(
        build_print_plan(&zero_pages, 0),
        Err(PrintError::InvalidRange(_))
    ));

    let copy_bomb = PrintJobConfig {
        range_spec: None,
        parity: PrintParity::All,
        copies: 1000,
        collate: true,
    };
    assert!(matches!(
        build_print_plan(&copy_bomb, 10),
        Err(PrintError::TooManyCopies(1000))
    ));

    let page_bomb = PrintJobConfig {
        range_spec: None,
        parity: PrintParity::All,
        copies: 600,
        collate: true,
    };
    assert!(matches!(
        build_print_plan(&page_bomb, 10),
        Err(PrintError::TooManyPages(6000))
    ));

    let huge_doc = PrintJobConfig {
        range_spec: None,
        parity: PrintParity::OddOnly,
        copies: 1,
        collate: true,
    };
    assert!(matches!(
        build_print_plan(&huge_doc, usize::MAX),
        Err(PrintError::TooManyPages(_))
    ));
}

#[test]
fn resolves_section_paper_tray_hints_with_explicit_override() {
    use rocx_paint_ir::PageDisplayList;

    let mut p0 = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    p0.paper_tray_id = Some(1);
    let mut p1 = PageDisplayList::new(1, 612.0, 792.0).unwrap();
    p1.paper_tray_id = Some(4);
    let p2 = PageDisplayList::new(2, 612.0, 792.0).unwrap();
    let pages = [p0, p1, p2];

    let cfg_auto = crate::PrintPipelineConfig::default();
    assert_eq!(
        crate::resolve_page_tray_hints(&pages, &cfg_auto),
        vec![Some("1".to_owned()), Some("4".to_owned()), None]
    );
    assert_eq!(
        crate::resolve_effective_tray(&pages, &cfg_auto).as_deref(),
        Some("1")
    );

    let cfg_override = crate::PrintPipelineConfig {
        tray: Some("Tray2".to_owned()),
        ..crate::PrintPipelineConfig::default()
    };
    assert_eq!(
        crate::resolve_page_tray_hints(&pages, &cfg_override),
        vec![
            Some("Tray2".to_owned()),
            Some("Tray2".to_owned()),
            Some("Tray2".to_owned())
        ]
    );
    assert_eq!(
        crate::resolve_effective_tray(&pages, &cfg_override).as_deref(),
        Some("Tray2")
    );
}
