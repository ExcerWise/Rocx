use std::collections::BTreeMap;

use rocx_contracts::{CitationStyle, ResourceLimits};

use super::{
    BibAuthor, BibSource, BibSourceType, BibliographyStore, MAX_BIB_AUTHORS, MAX_BIB_FIELD_LEN,
    format_bibliography_entry, format_inline_citation, read_bibliography_from_package,
    sort_bibliography_sources, write_bibliography_to_package,
};
use crate::namespaces::BIB_NS;
use crate::opc::{REL_TYPE_CUSTOM_XML, REL_TYPE_CUSTOM_XML_PROPS};
use crate::package::OoxmlPackage;
use crate::package_edit::validate_package_invariants;

#[test]
fn bibliography_custom_xml_round_trip_invariants_and_six_styles() {
    let mut pkg = OoxmlPackage::new_blank();

    let src_a = BibSource {
        tag: "Zeta24".to_owned(),
        source_type: BibSourceType::Book,
        title: "Systems Programming in Rust".to_owned(),
        authors: vec![BibAuthor {
            first: "Alice".to_owned(),
            middle: "M.".to_owned(),
            last: "Zeta".to_owned(),
            corporate: None,
        }],
        year: "2024".to_owned(),
        publisher: "Acme Press".to_owned(),
        city: "Berlin".to_owned(),
        journal_name: String::new(),
        volume: String::new(),
        issue: String::new(),
        pages: String::new(),
        url: "https://example.org/rust".to_owned(),
        doi: "10.1000/zeta".to_owned(),
        access_date: "2026-01-10".to_owned(),
    };
    let src_b = BibSource {
        tag: "Alpha20".to_owned(),
        source_type: BibSourceType::JournalArticle,
        title: "Layout Convergence".to_owned(),
        authors: vec![
            BibAuthor {
                first: "Bob".to_owned(),
                middle: String::new(),
                last: "Alpha".to_owned(),
                corporate: None,
            },
            BibAuthor {
                first: "Carol".to_owned(),
                middle: String::new(),
                last: "Beta".to_owned(),
                corporate: None,
            },
        ],
        year: "2020".to_owned(),
        publisher: String::new(),
        city: String::new(),
        journal_name: "J. Doc. Eng.".to_owned(),
        volume: "12".to_owned(),
        issue: "3".to_owned(),
        pages: "10-25".to_owned(),
        url: String::new(),
        doi: String::new(),
        access_date: String::new(),
    };

    src_a.validate().expect("src_a valid");
    src_b.validate().expect("src_b valid");

    let mut bad_url = src_a.clone();
    bad_url.url = "javascript:alert(1)".to_owned();
    assert!(bad_url.validate().is_err());

    let mut sources = BTreeMap::new();
    sources.insert(src_a.tag.clone(), src_a.clone());
    sources.insert(src_b.tag.clone(), src_b.clone());
    let store = BibliographyStore {
        selected_style: CitationStyle::Ieee,
        sources,
    };

    write_bibliography_to_package(&mut pkg, &store).expect("write customXml");
    validate_package_invariants(&pkg).expect("package invariants valid");

    // Verify customXml/item1.xml + itemProps1.xml + relationships exist.
    let main_id = pkg.main_part_id().clone();
    let custom_rels: Vec<_> = pkg
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .filter(|r| r.rel_type == REL_TYPE_CUSTOM_XML)
        .cloned()
        .collect();
    assert_eq!(custom_rels.len(), 1);
    let item_id = custom_rels[0].resolved_target.clone().expect("item target");
    let props_rels: Vec<_> = pkg
        .relationships()
        .for_owner(Some(&item_id))
        .iter()
        .filter(|r| r.rel_type == REL_TYPE_CUSTOM_XML_PROPS)
        .cloned()
        .collect();
    assert_eq!(props_rels.len(), 1);
    let props_id = props_rels[0].resolved_target.clone().expect("props target");
    let props_part = pkg.part(&props_id).expect("props part present");
    let props_xml = String::from_utf8(crate::serialize_ooxml_part(props_part).unwrap()).unwrap();
    assert!(props_xml.contains(BIB_NS));

    // Round-trip through .docx zip bytes.
    let bytes = pkg.to_bytes().expect("zip bytes");
    let (reopened, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    validate_package_invariants(&reopened).expect("reopened invariants");
    let loaded = read_bibliography_from_package(&reopened);
    assert_eq!(loaded, store);

    // Verify all 6 citation styles produce distinct non-empty inline & bibliography formatting.
    let cited_order = vec![src_a.tag.clone(), src_b.tag.clone()];
    let all_refs = vec![&src_a, &src_b];
    let ieee_sorted = sort_bibliography_sources(&all_refs, CitationStyle::Ieee, &cited_order);
    assert_eq!(ieee_sorted[0].0, Some(1));
    assert_eq!(ieee_sorted[0].1.tag, "Zeta24");
    assert_eq!(ieee_sorted[1].0, Some(2));
    assert_eq!(ieee_sorted[1].1.tag, "Alpha20");

    let apa_sorted = sort_bibliography_sources(&all_refs, CitationStyle::Apa, &cited_order);
    assert_eq!(apa_sorted[0].0, None);
    assert_eq!(apa_sorted[0].1.tag, "Alpha20");
    assert_eq!(apa_sorted[1].1.tag, "Zeta24");

    let mut inlines = Vec::new();
    for style in [
        CitationStyle::Apa,
        CitationStyle::Mla,
        CitationStyle::Chicago,
        CitationStyle::Ieee,
        CitationStyle::Harvard,
        CitationStyle::Iso690,
    ] {
        let inline = format_inline_citation(
            &src_b,
            style,
            (style == CitationStyle::Ieee).then_some(2),
            Some("14"),
            false,
            false,
            false,
        );
        let entry =
            format_bibliography_entry(&src_b, style, (style == CitationStyle::Ieee).then_some(2));
        assert!(!inline.is_empty(), "empty inline for {style:?}");
        assert!(!entry.is_empty(), "empty entry for {style:?}");
        inlines.push(inline);
    }
    assert_eq!(inlines[0], "(Alpha & Beta, 2020, p. 14)");
    assert_eq!(inlines[1], "(Alpha and Beta 14)");
    assert_eq!(inlines[2], "(Alpha and Beta 2020, 14)");
    assert_eq!(inlines[3], "[2, p. 14]");
    assert_eq!(inlines[4], "(Alpha and Beta, 2020, p. 14)");
    assert_eq!(inlines[5], "(ALPHA and BETA 2020, p. 14)");
}

#[test]
fn bib_source_validation_rejects_bad_tags_limits_and_suppress_flags() {
    let mut s = BibSource {
        tag: "Valid_1".to_owned(),
        source_type: BibSourceType::InternetSite,
        title: "Web Spec".to_owned(),
        authors: vec![BibAuthor {
            first: String::new(),
            middle: String::new(),
            last: String::new(),
            corporate: Some("W3C".to_owned()),
        }],
        year: "2025".to_owned(),
        url: "https://w3.org/spec".to_owned(),
        ..BibSource::default()
    };
    assert!(s.validate().is_ok());

    for bad_tag in ["", "has space", "non_ascii_ä", "quote\"", "back\\slash"] {
        let mut bad = s.clone();
        bad.tag = bad_tag.to_owned();
        assert!(bad.validate().is_err(), "tag `{bad_tag}` must fail");
    }
    let mut too_long_tag = s.clone();
    too_long_tag.tag = "a".repeat(65);
    assert!(too_long_tag.validate().is_err());

    let mut too_long_title = s.clone();
    too_long_title.title = "x".repeat(MAX_BIB_FIELD_LEN + 1);
    assert!(too_long_title.validate().is_err());

    let mut too_many_authors = s.clone();
    too_many_authors.authors = vec![
        BibAuthor {
            first: "A".to_owned(),
            middle: String::new(),
            last: "B".to_owned(),
            corporate: None,
        };
        MAX_BIB_AUTHORS + 1
    ];
    assert!(too_many_authors.validate().is_err());

    // Suppress author / year / title checks.
    assert_eq!(
        format_inline_citation(&s, CitationStyle::Apa, None, None, true, false, false),
        "(2025)"
    );
    assert_eq!(
        format_inline_citation(&s, CitationStyle::Apa, None, None, false, true, false),
        "(W3C)"
    );
    assert_eq!(
        format_inline_citation(&s, CitationStyle::Apa, None, Some("9"), true, true, false),
        "(Web Spec, p. 9)"
    );
    assert_eq!(
        format_inline_citation(&s, CitationStyle::Apa, None, Some("9"), true, true, true),
        "(p. 9)"
    );
    s.authors.clear();
    assert_eq!(
        format_inline_citation(&s, CitationStyle::Apa, None, None, false, false, false),
        "(Web Spec, 2025)"
    );
    assert_eq!(
        format_inline_citation(&s, CitationStyle::Apa, None, None, false, false, true),
        "(2025)"
    );
}

#[test]
fn write_bibliography_skips_unrelated_custom_xml_parts() {
    let mut pkg = OoxmlPackage::new_blank();
    let custom_id = rocx_contracts::PartId::new("customXml/item1.xml").unwrap();
    let mut alloc = crate::tree::NodeIdAllocator::new();
    let custom_root = super::ns_elem(
        &mut alloc,
        "",
        "https://example.org/other",
        "Data",
        Vec::new(),
        vec![crate::xml::NamespaceBinding {
            prefix: String::new(),
            namespace: crate::namespaces::XmlNamespace::from_uri("https://example.org/other"),
        }],
        Vec::new(),
    );
    crate::package_edit::ensure_part(
        &mut pkg,
        crate::tree::OoxmlPart {
            part_id: custom_id,
            content_type: crate::opc::CONTENT_TYPE_XML.to_owned(),
            root: custom_root,
        },
    )
    .unwrap();

    let mut store = BibliographyStore::default();
    store.sources.insert(
        "K1".to_owned(),
        BibSource {
            tag: "K1".to_owned(),
            title: "Doc".to_owned(),
            ..BibSource::default()
        },
    );
    write_bibliography_to_package(&mut pkg, &store).expect("must allocate item2");
    validate_package_invariants(&pkg).expect("valid invariants");
    assert!(
        pkg.part(&rocx_contracts::PartId::new("customXml/item2.xml").unwrap())
            .is_some()
    );
    assert_eq!(read_bibliography_from_package(&pkg), store);
}

#[test]
fn sort_bibliography_sources_skips_unknown_or_deleted_cited_tags_in_ieee_order() {
    let src_a = BibSource {
        tag: "Alpha20".to_owned(),
        source_type: BibSourceType::Book,
        title: "Alpha Book".to_owned(),
        authors: vec![BibAuthor {
            first: "Alice".to_owned(),
            middle: String::new(),
            last: "Alpha".to_owned(),
            corporate: None,
        }],
        year: "2020".to_owned(),
        ..BibSource::default()
    };
    let src_b = BibSource {
        tag: "Beta21".to_owned(),
        source_type: BibSourceType::Book,
        title: "Beta Book".to_owned(),
        authors: vec![BibAuthor {
            first: "Bob".to_owned(),
            middle: String::new(),
            last: "Beta".to_owned(),
            corporate: None,
        }],
        year: "2021".to_owned(),
        ..BibSource::default()
    };
    let cited_order = vec![
        "DeletedEarly".to_owned(),
        "Beta21".to_owned(),
        "DeletedMid".to_owned(),
        "Alpha20".to_owned(),
    ];
    let sorted = sort_bibliography_sources(&[&src_a, &src_b], CitationStyle::Ieee, &cited_order);
    assert_eq!(sorted.len(), 2);
    assert_eq!(sorted[0].0, Some(1));
    assert_eq!(sorted[0].1.tag, "Beta21");
    assert_eq!(sorted[1].0, Some(2));
    assert_eq!(sorted[1].1.tag, "Alpha20");
    assert!(
        format_bibliography_entry(sorted[0].1, CitationStyle::Ieee, sorted[0].0)
            .starts_with("[1] ")
    );
    assert!(
        format_bibliography_entry(sorted[1].1, CitationStyle::Ieee, sorted[1].0)
            .starts_with("[2] ")
    );
}

#[test]
fn all_17_st_source_types_round_trip_and_format_across_all_6_styles() {
    assert_eq!(std::mem::size_of::<BibSourceType>(), 1);
    assert_eq!(BibSourceType::ALL.len(), 17);

    let mut store = BibliographyStore {
        selected_style: CitationStyle::Apa,
        sources: BTreeMap::new(),
    };
    for (idx, &st) in BibSourceType::ALL.iter().enumerate() {
        let tok = st.as_ooxml_str();
        assert_eq!(BibSourceType::from_ooxml_str(tok), Some(st));
        assert_eq!(
            BibSourceType::from_ooxml_str(&tok.to_ascii_lowercase()),
            Some(st)
        );
        let tag = format!("Src{idx}");
        let src = BibSource {
            tag: tag.clone(),
            source_type: st,
            title: format!("Work {tok}"),
            authors: vec![BibAuthor {
                first: "Ada".to_owned(),
                middle: String::new(),
                last: "Lovelace".to_owned(),
                corporate: None,
            }],
            year: "2025".to_owned(),
            publisher: "Press".to_owned(),
            ..BibSource::default()
        };
        for style in [
            CitationStyle::Apa,
            CitationStyle::Mla,
            CitationStyle::Chicago,
            CitationStyle::Ieee,
            CitationStyle::Harvard,
            CitationStyle::Iso690,
        ] {
            let inline =
                format_inline_citation(&src, style, Some(idx + 1), None, false, false, false);
            let entry = format_bibliography_entry(&src, style, Some(idx + 1));
            assert!(!inline.is_empty(), "empty inline for {st:?} / {style:?}");
            assert!(!entry.is_empty(), "empty entry for {st:?} / {style:?}");
        }
        store.sources.insert(tag, src);
    }

    let mut pkg = OoxmlPackage::new_blank();
    write_bibliography_to_package(&mut pkg, &store).expect("write all 17 types");
    let bytes = pkg.to_bytes().expect("serialize");
    let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload");
    assert_eq!(read_bibliography_from_package(&reloaded), store);
}
