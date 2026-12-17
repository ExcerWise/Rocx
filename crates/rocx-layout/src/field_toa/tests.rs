use rocx_contracts::NodeId;

use super::{
    CollectedTaEntry, ToaSpec, build_toa_entries, parse_toa_switches, toa_category_heading,
};

#[test]
fn toa_switches_grouping_passim_and_range_collapse() {
    let spec = parse_toa_switches(&[
        "\\c".to_owned(),
        "1".to_owned(),
        "\\h".to_owned(),
        "\\p".to_owned(),
        "\\g".to_owned(),
        "--".to_owned(),
    ]);
    assert_eq!(spec.category, Some(1));
    assert!(spec.include_heading);
    assert!(spec.use_passim);
    assert_eq!(spec.range_separator, "--");
    assert_eq!(toa_category_heading(1), "Cases");
    assert_eq!(toa_category_heading(99), "Authorities");

    let mut entries = Vec::new();
    for p in 1usize..=5 {
        entries.push(CollectedTaEntry {
            long_citation: "Marbury v. Madison, 5 U.S. 137".to_owned(),
            short_citation: Some("Marbury".to_owned()),
            category: 1,
            bold_page: true,
            italic_page: false,
            range_bookmark: None,
            page_index: p - 1,
            page_number: p.to_string(),
            paragraph_id: NodeId(p as u64),
        });
    }
    for p in [1usize, 2, 3, 7] {
        entries.push(CollectedTaEntry {
            long_citation: "Brown v. Board, 347 U.S. 483".to_owned(),
            short_citation: Some("Brown".to_owned()),
            category: 1,
            bold_page: false,
            italic_page: true,
            range_bookmark: None,
            page_index: p - 1,
            page_number: p.to_string(),
            paragraph_id: NodeId(100 + p as u64),
        });
    }
    entries.push(CollectedTaEntry {
        long_citation: "42 U.S.C. 1983".to_owned(),
        short_citation: None,
        category: 2,
        bold_page: false,
        italic_page: false,
        range_bookmark: None,
        page_index: 0,
        page_number: "1".to_owned(),
        paragraph_id: NodeId(200),
    });

    let groups = build_toa_entries(&entries, &spec);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].heading, "Cases");
    assert_eq!(groups[0].entries.len(), 2);
    assert_eq!(
        groups[0].entries[0].long_citation,
        "Brown v. Board, 347 U.S. 483"
    );
    assert_eq!(groups[0].entries[0].pages_text, "1--3, 7");
    assert!(groups[0].entries[0].italic_page);
    assert_eq!(groups[0].entries[1].pages_text, "passim");

    let mut no_fmt_spec = spec;
    no_fmt_spec.omit_formatting = true;
    no_fmt_spec.use_passim = false;
    let groups2 = build_toa_entries(&entries, &no_fmt_spec);
    assert!(!groups2[0].entries[0].italic_page);
    assert_eq!(groups2[0].entries[1].pages_text, "1--5");

    // Short-only entry followed later by explicit \l upgrades long_citation.
    let upgrade_entries = vec![
        CollectedTaEntry {
            long_citation: String::new(),
            short_citation: Some("Roe".to_owned()),
            category: 1,
            bold_page: false,
            italic_page: false,
            range_bookmark: None,
            page_index: 0,
            page_number: "1".to_owned(),
            paragraph_id: NodeId(301),
        },
        CollectedTaEntry {
            long_citation: "Roe v. Wade, 410 U.S. 113".to_owned(),
            short_citation: Some("Roe".to_owned()),
            category: 1,
            bold_page: true,
            italic_page: false,
            range_bookmark: None,
            page_index: 2,
            page_number: "3".to_owned(),
            paragraph_id: NodeId(302),
        },
    ];
    let upgraded = build_toa_entries(&upgrade_entries, &ToaSpec::default());
    assert_eq!(upgraded.len(), 1);
    assert_eq!(upgraded[0].entries.len(), 1);
    assert_eq!(
        upgraded[0].entries[0].long_citation,
        "Roe v. Wade, 410 U.S. 113"
    );
    assert_eq!(upgraded[0].entries[0].pages_text, "1, 3");
    assert!(upgraded[0].entries[0].bold_page);
}
