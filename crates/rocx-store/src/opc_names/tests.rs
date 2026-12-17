use rocx_contracts::PartId;

use super::{
    normalize_part_name, part_name_key, rels_owner_of, rels_part_for, resolve_internal_target,
};

#[test]
fn normalizes_and_resolves_opc_paths_and_rejects_traversal() {
    assert_eq!(
        normalize_part_name("/word/document.xml").unwrap().as_str(),
        "word/document.xml"
    );
    assert_eq!(
        normalize_part_name("word/media/My Image.png")
            .unwrap()
            .as_str(),
        "word/media/My%20Image.png"
    );
    assert_eq!(part_name_key("word/Document.XML"), "word/document.xml");
    assert_eq!(
        resolve_internal_target(
            Some(&PartId::new("word/document.xml").unwrap()),
            "../docProps/core.xml"
        )
        .unwrap()
        .as_str(),
        "docProps/core.xml"
    );
    assert_eq!(rels_part_for(None).unwrap().as_str(), "_rels/.rels");
    assert_eq!(
        rels_part_for(Some(&PartId::new("word/document.xml").unwrap()))
            .unwrap()
            .as_str(),
        "word/_rels/document.xml.rels"
    );
    assert_eq!(
        rels_part_for(Some(&PartId::new("document.xml").unwrap()))
            .unwrap()
            .as_str(),
        "_rels/document.xml.rels"
    );
    assert_eq!(
        rels_owner_of(&PartId::new("_rels/.rels").unwrap()),
        Some(None)
    );
    assert_eq!(
        rels_owner_of(&PartId::new("word/_rels/document.xml.rels").unwrap()),
        Some(Some(PartId::new("word/document.xml").unwrap()))
    );
    assert_eq!(
        rels_owner_of(&PartId::new("_rels/document.xml.rels").unwrap()),
        Some(Some(PartId::new("document.xml").unwrap()))
    );
    assert_eq!(
        rels_owner_of(&PartId::new("word/document.xml").unwrap()),
        None
    );
    assert!(rels_part_for(Some(&PartId::new("word/foo.RELS").unwrap())).is_err());
    assert_eq!(
        rels_owner_of(&PartId::new("word/_rels/doc.xml.RELS").unwrap()),
        Some(Some(PartId::new("word/doc.xml").unwrap()))
    );
    assert_eq!(rels_owner_of(&PartId::new("word/doc😀").unwrap()), None);

    for hostile in [
        "",
        "word/../evil.xml",
        "word/./a.xml",
        "word\\a.xml",
        "C:/win.ini",
        "//srv/s",
        "word/%2e%2e/a.xml",
        "word/a%2fb.xml",
        "word/a%5cb.xml",
        "word/trail./a.xml",
        "word/__proto__/a.xml",
        "word/constructor/a.xml",
        "word/prototype/a.xml",
        "word/a\x00.xml",
        "word/a\x7f.xml",
        "word/a\tb.xml",
    ] {
        assert!(
            normalize_part_name(hostile).is_err(),
            "expected reject: {hostile}"
        );
    }

    assert!(
        resolve_internal_target(
            Some(&PartId::new("word/document.xml").unwrap()),
            "../../escape.xml"
        )
        .is_err()
    );
    assert!(
        resolve_internal_target(
            Some(&PartId::new("word/document.xml").unwrap()),
            "https://evil.example/a.xml"
        )
        .is_err()
    );
    assert!(
        resolve_internal_target(None, "/word/styles.xml")
            .unwrap()
            .as_str()
            == "word/styles.xml"
    );
}
