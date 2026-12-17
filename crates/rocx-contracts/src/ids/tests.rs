use super::{CommandId, NodeId, PartId, RevisionId, SlotId};
use crate::errors::EngineError;

#[test]
fn validates_identifiers() {
    assert_eq!(
        PartId::new("word/document.xml")
            .expect("valid part")
            .as_str(),
        "word/document.xml"
    );
    assert_eq!(
        PartId::new("_rels/.rels")
            .expect("valid rels part")
            .as_str(),
        "_rels/.rels"
    );
    assert_eq!(
        CommandId::new("edit.bold").expect("valid command").as_str(),
        "edit.bold"
    );
    assert_eq!(
        SlotId::new("text.bold").expect("valid slot").as_str(),
        "text.bold"
    );
    assert_eq!(NodeId(42).to_string(), "42");
    assert_eq!(RevisionId(7).to_string(), "7");

    for invalid_part in [
        "",
        " ",
        "word/doc ument.xml",
        "word/\tdocument.xml",
        "word/document.xml\x00",
        "/word/document.xml",
        r"\word\document.xml",
        r"word\document.xml",
        "..",
        "../secret.xml",
        "word/../secrets.xml",
        "word/./document.xml",
        "word//document.xml",
        "word/",
    ] {
        assert!(
            matches!(
                PartId::new(invalid_part),
                Err(EngineError::InvalidIdentifier(_))
            ),
            "expected PartId::new({invalid_part:?}) to fail"
        );
    }

    for invalid_token in ["", " ", "edit\nbold", "edit\tbold", "edit bold", "x\x7f"] {
        assert!(
            matches!(
                CommandId::new(invalid_token),
                Err(EngineError::InvalidIdentifier(_))
            ),
            "expected CommandId::new({invalid_token:?}) to fail"
        );
        assert!(
            matches!(
                SlotId::new(invalid_token),
                Err(EngineError::InvalidIdentifier(_))
            ),
            "expected SlotId::new({invalid_token:?}) to fail"
        );
    }
}

#[test]
fn deserialize_enforces_identifier_invariants() {
    use serde::Deserialize;
    use serde::de::IntoDeserializer;
    use serde::de::value::Error as DeError;

    let valid_part: serde::de::value::StringDeserializer<DeError> =
        "word/document.xml".to_owned().into_deserializer();
    assert_eq!(
        PartId::deserialize(valid_part)
            .expect("valid part")
            .as_str(),
        "word/document.xml"
    );

    for bad_part in ["", "../secret.xml", "/word/document.xml", "word/a b.xml"] {
        let de: serde::de::value::StringDeserializer<DeError> =
            bad_part.to_owned().into_deserializer();
        assert!(
            PartId::deserialize(de).is_err(),
            "expected PartId deserialize({bad_part:?}) to fail"
        );
    }

    for bad_token in ["", " ", "edit\nbold"] {
        let cmd_de: serde::de::value::StringDeserializer<DeError> =
            bad_token.to_owned().into_deserializer();
        assert!(CommandId::deserialize(cmd_de).is_err());

        let slot_de: serde::de::value::StringDeserializer<DeError> =
            bad_token.to_owned().into_deserializer();
        assert!(SlotId::deserialize(slot_de).is_err());
    }
}
