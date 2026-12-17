use super::{
    AuthorColorIndex, AuthorIdentity, CommentAnchorSpan, CommentThreadId, MarkupFilter,
    MarkupViewMode, RevisionChangeId, RevisionDecoration, RevisionKind,
};
use crate::errors::EngineError;
use crate::ids::{NodeId, PartId};

mod serde_roundtrip {
    use std::collections::BTreeMap;
    use std::fmt;

    use serde::de::value::{MapDeserializer, SeqDeserializer};
    use serde::de::{
        self, Deserialize, Deserializer, EnumAccess, IntoDeserializer, VariantAccess, Visitor,
    };
    use serde::ser::{
        self, Impossible, Serialize, SerializeMap, SerializeSeq, SerializeStruct, Serializer,
    };

    #[derive(Debug)]
    pub(super) struct CodecError(String);

    impl fmt::Display for CodecError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(&self.0)
        }
    }

    impl std::error::Error for CodecError {}

    impl ser::Error for CodecError {
        fn custom<T: fmt::Display>(msg: T) -> Self {
            Self(msg.to_string())
        }
    }

    impl de::Error for CodecError {
        fn custom<T: fmt::Display>(msg: T) -> Self {
            Self(msg.to_string())
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(super) enum Value {
        Bool(bool),
        U64(u64),
        Str(String),
        Seq(Vec<Self>),
        Map(BTreeMap<String, Self>),
    }

    struct ValueSerializer;

    struct SeqCollector(Vec<Value>);

    impl SerializeSeq for SeqCollector {
        type Ok = Value;
        type Error = CodecError;

        fn serialize_element<T: ?Sized + Serialize>(
            &mut self,
            value: &T,
        ) -> Result<(), CodecError> {
            self.0.push(value.serialize(ValueSerializer)?);
            Ok(())
        }

        fn end(self) -> Result<Value, CodecError> {
            Ok(Value::Seq(self.0))
        }
    }

    struct MapCollector {
        entries: BTreeMap<String, Value>,
        next_key: Option<String>,
    }

    impl SerializeMap for MapCollector {
        type Ok = Value;
        type Error = CodecError;

        fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), CodecError> {
            match key.serialize(ValueSerializer)? {
                Value::Str(s) => {
                    self.next_key = Some(s);
                    Ok(())
                }
                _ => Err(ser::Error::custom("map key must be string")),
            }
        }

        fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), CodecError> {
            let key = self
                .next_key
                .take()
                .ok_or_else(|| ser::Error::custom("missing map key"))?;
            self.entries.insert(key, value.serialize(ValueSerializer)?);
            Ok(())
        }

        fn end(self) -> Result<Value, CodecError> {
            Ok(Value::Map(self.entries))
        }
    }

    impl SerializeStruct for MapCollector {
        type Ok = Value;
        type Error = CodecError;

        fn serialize_field<T: ?Sized + Serialize>(
            &mut self,
            key: &'static str,
            value: &T,
        ) -> Result<(), CodecError> {
            self.entries
                .insert(key.to_owned(), value.serialize(ValueSerializer)?);
            Ok(())
        }

        fn end(self) -> Result<Value, CodecError> {
            Ok(Value::Map(self.entries))
        }
    }

    impl Serializer for ValueSerializer {
        type Ok = Value;
        type Error = CodecError;
        type SerializeSeq = SeqCollector;
        type SerializeTuple = SeqCollector;
        type SerializeTupleStruct = Impossible<Value, CodecError>;
        type SerializeTupleVariant = Impossible<Value, CodecError>;
        type SerializeMap = MapCollector;
        type SerializeStruct = MapCollector;
        type SerializeStructVariant = Impossible<Value, CodecError>;

        fn serialize_bool(self, v: bool) -> Result<Value, CodecError> {
            Ok(Value::Bool(v))
        }

        fn serialize_i8(self, _v: i8) -> Result<Value, CodecError> {
            Err(ser::Error::custom("unsupported i8"))
        }

        fn serialize_i16(self, _v: i16) -> Result<Value, CodecError> {
            Err(ser::Error::custom("unsupported i16"))
        }

        fn serialize_i32(self, _v: i32) -> Result<Value, CodecError> {
            Err(ser::Error::custom("unsupported i32"))
        }

        fn serialize_i64(self, _v: i64) -> Result<Value, CodecError> {
            Err(ser::Error::custom("unsupported i64"))
        }

        fn serialize_u8(self, v: u8) -> Result<Value, CodecError> {
            Ok(Value::U64(u64::from(v)))
        }

        fn serialize_u16(self, v: u16) -> Result<Value, CodecError> {
            Ok(Value::U64(u64::from(v)))
        }

        fn serialize_u32(self, v: u32) -> Result<Value, CodecError> {
            Ok(Value::U64(u64::from(v)))
        }

        fn serialize_u64(self, v: u64) -> Result<Value, CodecError> {
            Ok(Value::U64(v))
        }

        fn serialize_f32(self, _v: f32) -> Result<Value, CodecError> {
            Err(ser::Error::custom("unsupported f32"))
        }

        fn serialize_f64(self, _v: f64) -> Result<Value, CodecError> {
            Err(ser::Error::custom("unsupported f64"))
        }

        fn serialize_char(self, v: char) -> Result<Value, CodecError> {
            Ok(Value::Str(v.to_string()))
        }

        fn serialize_str(self, v: &str) -> Result<Value, CodecError> {
            Ok(Value::Str(v.to_owned()))
        }

        fn serialize_bytes(self, _v: &[u8]) -> Result<Value, CodecError> {
            Err(ser::Error::custom("unsupported bytes"))
        }

        fn serialize_none(self) -> Result<Value, CodecError> {
            Err(ser::Error::custom("unsupported none"))
        }

        fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<Value, CodecError> {
            value.serialize(self)
        }

        fn serialize_unit(self) -> Result<Value, CodecError> {
            Err(ser::Error::custom("unsupported unit"))
        }

        fn serialize_unit_struct(self, _name: &'static str) -> Result<Value, CodecError> {
            Err(ser::Error::custom("unsupported unit struct"))
        }

        fn serialize_unit_variant(
            self,
            _name: &'static str,
            _variant_index: u32,
            variant: &'static str,
        ) -> Result<Value, CodecError> {
            Ok(Value::Str(variant.to_owned()))
        }

        fn serialize_newtype_struct<T: ?Sized + Serialize>(
            self,
            _name: &'static str,
            value: &T,
        ) -> Result<Value, CodecError> {
            value.serialize(self)
        }

        fn serialize_newtype_variant<T: ?Sized + Serialize>(
            self,
            _name: &'static str,
            _variant_index: u32,
            _variant: &'static str,
            _value: &T,
        ) -> Result<Value, CodecError> {
            Err(ser::Error::custom("unsupported newtype variant"))
        }

        fn serialize_seq(self, len: Option<usize>) -> Result<SeqCollector, CodecError> {
            Ok(SeqCollector(Vec::with_capacity(len.unwrap_or(0))))
        }

        fn serialize_tuple(self, len: usize) -> Result<SeqCollector, CodecError> {
            Ok(SeqCollector(Vec::with_capacity(len)))
        }

        fn serialize_tuple_struct(
            self,
            _name: &'static str,
            _len: usize,
        ) -> Result<Self::SerializeTupleStruct, CodecError> {
            Err(ser::Error::custom("unsupported tuple struct"))
        }

        fn serialize_tuple_variant(
            self,
            _name: &'static str,
            _variant_index: u32,
            _variant: &'static str,
            _len: usize,
        ) -> Result<Self::SerializeTupleVariant, CodecError> {
            Err(ser::Error::custom("unsupported tuple variant"))
        }

        fn serialize_map(self, _len: Option<usize>) -> Result<MapCollector, CodecError> {
            Ok(MapCollector {
                entries: BTreeMap::new(),
                next_key: None,
            })
        }

        fn serialize_struct(
            self,
            _name: &'static str,
            _len: usize,
        ) -> Result<MapCollector, CodecError> {
            Ok(MapCollector {
                entries: BTreeMap::new(),
                next_key: None,
            })
        }

        fn serialize_struct_variant(
            self,
            _name: &'static str,
            _variant_index: u32,
            _variant: &'static str,
            _len: usize,
        ) -> Result<Self::SerializeStructVariant, CodecError> {
            Err(ser::Error::custom("unsupported struct variant"))
        }
    }

    impl serde::ser::SerializeTuple for SeqCollector {
        type Ok = Value;
        type Error = CodecError;

        fn serialize_element<T: ?Sized + Serialize>(
            &mut self,
            value: &T,
        ) -> Result<(), CodecError> {
            self.0.push(value.serialize(ValueSerializer)?);
            Ok(())
        }

        fn end(self) -> Result<Value, CodecError> {
            Ok(Value::Seq(self.0))
        }
    }

    struct UnitVariantAccess;

    impl<'de> VariantAccess<'de> for UnitVariantAccess {
        type Error = CodecError;

        fn unit_variant(self) -> Result<(), CodecError> {
            Ok(())
        }

        fn newtype_variant_seed<T: de::DeserializeSeed<'de>>(
            self,
            _seed: T,
        ) -> Result<T::Value, CodecError> {
            Err(de::Error::custom("expected unit variant"))
        }

        fn tuple_variant<V: Visitor<'de>>(
            self,
            _len: usize,
            _visitor: V,
        ) -> Result<V::Value, CodecError> {
            Err(de::Error::custom("expected unit variant"))
        }

        fn struct_variant<V: Visitor<'de>>(
            self,
            _fields: &'static [&'static str],
            _visitor: V,
        ) -> Result<V::Value, CodecError> {
            Err(de::Error::custom("expected unit variant"))
        }
    }

    struct UnitEnumAccess(String);

    impl<'de> EnumAccess<'de> for UnitEnumAccess {
        type Error = CodecError;
        type Variant = UnitVariantAccess;

        fn variant_seed<V: de::DeserializeSeed<'de>>(
            self,
            seed: V,
        ) -> Result<(V::Value, Self::Variant), CodecError> {
            let variant = seed.deserialize(self.0.into_deserializer())?;
            Ok((variant, UnitVariantAccess))
        }
    }

    impl<'de> IntoDeserializer<'de, CodecError> for Value {
        type Deserializer = Self;

        fn into_deserializer(self) -> Self::Deserializer {
            self
        }
    }

    impl<'de> Deserializer<'de> for Value {
        type Error = CodecError;

        fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, CodecError> {
            match self {
                Self::Bool(v) => visitor.visit_bool(v),
                Self::U64(v) => visitor.visit_u64(v),
                Self::Str(v) => visitor.visit_string(v),
                Self::Seq(items) => visitor.visit_seq(SeqDeserializer::new(items.into_iter())),
                Self::Map(entries) => visitor.visit_map(MapDeserializer::new(entries.into_iter())),
            }
        }

        fn deserialize_newtype_struct<V: Visitor<'de>>(
            self,
            _name: &'static str,
            visitor: V,
        ) -> Result<V::Value, CodecError> {
            visitor.visit_newtype_struct(self)
        }

        fn deserialize_enum<V: Visitor<'de>>(
            self,
            _name: &'static str,
            _variants: &'static [&'static str],
            visitor: V,
        ) -> Result<V::Value, CodecError> {
            match self {
                Self::Str(variant) => visitor.visit_enum(UnitEnumAccess(variant)),
                _ => Err(de::Error::custom("expected enum variant string")),
            }
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
            bytes byte_buf option unit unit_struct seq tuple tuple_struct map struct
            identifier ignored_any
        }
    }

    pub(super) fn try_deserialize<T>(value: Value) -> Result<T, CodecError>
    where
        T: for<'de> Deserialize<'de>,
    {
        T::deserialize(value)
    }

    pub(super) fn round_trip<T>(value: &T) -> T
    where
        T: Serialize + for<'de> Deserialize<'de>,
    {
        let encoded = value.serialize(ValueSerializer).expect("serialize");
        T::deserialize(encoded).expect("deserialize")
    }
}

#[test]
fn markup_view_mode_defaults_to_no_markup() {
    assert_eq!(MarkupViewMode::default(), MarkupViewMode::NoMarkup);
}

#[test]
fn markup_filter_visibility_and_deterministic_fingerprint() {
    let mut filter = MarkupFilter::default();
    assert!(filter.show_insertions_deletions);
    assert!(filter.show_formatting);
    assert!(filter.show_comments);
    assert!(filter.is_author_visible("Alice"));
    assert!(filter.is_author_visible("Bob"));

    let baseline_fp = filter.fingerprint();
    assert_eq!(baseline_fp, MarkupFilter::default().fingerprint());

    filter.hidden_authors.insert("Bob".to_owned());
    assert!(!filter.is_author_visible("Bob"));
    assert!(filter.is_author_visible("Alice"));
    let hidden_bob_fp = filter.fingerprint();
    assert_ne!(hidden_bob_fp, baseline_fp);

    let mut toggled_ins = filter.clone();
    toggled_ins.show_insertions_deletions = false;
    assert_ne!(toggled_ins.fingerprint(), hidden_bob_fp);

    let mut toggled_fmt = filter.clone();
    toggled_fmt.show_formatting = false;
    assert_ne!(toggled_fmt.fingerprint(), hidden_bob_fp);

    let mut toggled_comments = filter.clone();
    toggled_comments.show_comments = false;
    assert_ne!(toggled_comments.fingerprint(), hidden_bob_fp);

    // Order-independent BTreeSet hashing and length-delimited boundary separation.
    let mut left = MarkupFilter::default();
    left.hidden_authors.insert("ab".to_owned());
    left.hidden_authors.insert("c".to_owned());

    let mut right = MarkupFilter::default();
    right.hidden_authors.insert("a".to_owned());
    right.hidden_authors.insert("bc".to_owned());
    assert_ne!(left.fingerprint(), right.fingerprint());
}

#[test]
fn author_identity_normalizes_initials_and_rejects_empty_or_control_chars() {
    let jane = AuthorIdentity::new("  Jane Marie Doe  ", None).expect("valid author");
    assert_eq!(jane.name, "Jane Marie Doe");
    assert_eq!(jane.initials, "JMD");

    let four_words = AuthorIdentity::new("one two three four", None).expect("valid author");
    assert_eq!(four_words.initials, "OTT");

    let unicode_name = AuthorIdentity::new("álvaro josé", None).expect("valid unicode author");
    assert_eq!(unicode_name.initials, "ÁJ");

    let emoji_name = AuthorIdentity::new("🦀 Alpha 🦊", None).expect("valid emoji author");
    assert_eq!(emoji_name.initials, "🦀A🦊");

    // Multi-byte UTF-8 initials truncation must land cleanly on char boundaries without panic.
    let explicit_boundary =
        AuthorIdentity::new("Alice", Some("  a🦀🦀🦀🦀  ")).expect("valid explicit initials");
    assert_eq!(explicit_boundary.initials, "a🦀🦀🦀");
    assert!(explicit_boundary.initials.len() <= AuthorIdentity::MAX_INITIALS_BYTES);

    let five_emojis =
        AuthorIdentity::new("Alice", Some("🦀🦀🦀🦀🦀")).expect("valid emoji initials");
    assert_eq!(five_emojis.initials, "🦀🦀🦀🦀");

    let accents =
        AuthorIdentity::new("Alice", Some("éééééééééé")).expect("valid accented initials");
    assert_eq!(accents.initials, "éééééééé");

    let empty_explicit =
        AuthorIdentity::new("Jane Doe", Some("")).expect("empty initials fall back");
    assert_eq!(empty_explicit.initials, "JD");

    let blank_explicit =
        AuthorIdentity::new("Jane Doe", Some("   ")).expect("blank initials fall back");
    assert_eq!(blank_explicit.initials, "JD");

    let max_name = "a".repeat(AuthorIdentity::MAX_NAME_BYTES);
    let max_author = AuthorIdentity::new(max_name.clone(), None).expect("256 bytes allowed");
    assert_eq!(max_author.name, max_name);

    for bad_name in [
        "",
        "   ",
        "\u{00A0}  ",
        "Alice\n",
        "Bob\x00",
        "Eve\t",
        "Dan\x7f",
        "Control\u{0085}",
    ] {
        assert!(
            matches!(
                AuthorIdentity::new(bad_name, None),
                Err(EngineError::InvalidIdentifier(_))
            ),
            "expected AuthorIdentity::new({bad_name:?}) to fail"
        );
    }

    let too_long = "a".repeat(AuthorIdentity::MAX_NAME_BYTES + 1);
    assert!(matches!(
        AuthorIdentity::new(too_long, None),
        Err(EngineError::InvalidIdentifier(_))
    ));

    for bad_initials in ["A\x07", "AB\n", "A\tB", "\x00"] {
        assert!(
            matches!(
                AuthorIdentity::new("Alice", Some(bad_initials)),
                Err(EngineError::InvalidIdentifier(_))
            ),
            "expected AuthorIdentity::new with initials {bad_initials:?} to fail"
        );
    }
}

#[test]
fn author_color_index_wraps_mod_eight_deterministically() {
    let observed: Vec<u8> = (0..16)
        .map(|idx| AuthorColorIndex::from_ordinal(idx).index())
        .collect();
    assert_eq!(
        observed,
        vec![0, 1, 2, 3, 4, 5, 6, 7, 0, 1, 2, 3, 4, 5, 6, 7]
    );
    assert_eq!(AuthorColorIndex(11).index(), 3);
}

#[test]
fn ids_display_and_validate_cleanly() {
    assert_eq!(RevisionChangeId(42).to_string(), "42");
    let thread = CommentThreadId::new("thread-1").expect("valid thread id");
    assert_eq!(thread.as_str(), "thread-1");
    assert_eq!(thread.to_string(), "thread-1");

    for bad in ["", " ", "a b", "a\nb", "a\x00b"] {
        assert!(matches!(
            CommentThreadId::new(bad),
            Err(EngineError::InvalidIdentifier(_))
        ));
    }
    let oversized = "t".repeat(CommentThreadId::MAX_BYTES + 1);
    assert!(matches!(
        CommentThreadId::new(oversized),
        Err(EngineError::InvalidIdentifier(_))
    ));
}

#[test]
fn review_types_serde_round_trip() {
    for mode in [
        MarkupViewMode::AllMarkup,
        MarkupViewMode::SimpleMarkup,
        MarkupViewMode::NoMarkup,
        MarkupViewMode::Original,
    ] {
        assert_eq!(serde_roundtrip::round_trip(&mode), mode);
    }

    let mut filter = MarkupFilter {
        show_insertions_deletions: true,
        show_formatting: false,
        show_comments: true,
        hidden_authors: std::collections::BTreeSet::new(),
    };
    filter.hidden_authors.insert("Bob".to_owned());
    filter.hidden_authors.insert("Carol".to_owned());
    assert_eq!(serde_roundtrip::round_trip(&filter), filter);

    let author = AuthorIdentity::new("Jane Marie Doe", None).expect("valid author");
    assert_eq!(serde_roundtrip::round_trip(&author), author);

    for kind in [
        RevisionKind::Insertion,
        RevisionKind::Deletion,
        RevisionKind::MoveFrom,
        RevisionKind::MoveTo,
        RevisionKind::FormatChange,
        RevisionKind::ParagraphMarkInsert,
        RevisionKind::ParagraphMarkDelete,
        RevisionKind::TableRowInsert,
        RevisionKind::TableRowDelete,
        RevisionKind::TableCellMerge,
        RevisionKind::TableCellInsert,
        RevisionKind::TableCellDelete,
        RevisionKind::NumberingChange,
        RevisionKind::CustomXmlInsert,
        RevisionKind::CustomXmlDelete,
        RevisionKind::CustomXmlMoveFrom,
        RevisionKind::CustomXmlMoveTo,
    ] {
        let decoration = RevisionDecoration {
            kind,
            author_color: AuthorColorIndex::from_ordinal(10),
        };
        assert_eq!(serde_roundtrip::round_trip(&decoration), decoration);
    }

    let change_id = RevisionChangeId(99);
    assert_eq!(serde_roundtrip::round_trip(&change_id), change_id);

    let thread_id = CommentThreadId::new("c-17").expect("valid");
    assert_eq!(serde_roundtrip::round_trip(&thread_id), thread_id);

    let anchor = CommentAnchorSpan {
        comment_id: "17".to_owned(),
        part_id: PartId::new("word/document.xml").expect("valid part"),
        paragraph_id: NodeId(101),
        utf16_start: 4,
        utf16_end: 19,
    };
    assert_eq!(serde_roundtrip::round_trip(&anchor), anchor);
}

fn author_payload(name: &str, initials: &str) -> serde_roundtrip::Value {
    use std::collections::BTreeMap;

    let mut map = BTreeMap::new();
    map.insert(
        "name".to_owned(),
        serde_roundtrip::Value::Str(name.to_owned()),
    );
    map.insert(
        "initials".to_owned(),
        serde_roundtrip::Value::Str(initials.to_owned()),
    );
    serde_roundtrip::Value::Map(map)
}

fn anchor_payload(
    comment_id: &str,
    part_id: &str,
    utf16_start: u64,
    utf16_end: u64,
) -> serde_roundtrip::Value {
    use std::collections::BTreeMap;

    let mut map = BTreeMap::new();
    map.insert(
        "comment_id".to_owned(),
        serde_roundtrip::Value::Str(comment_id.to_owned()),
    );
    map.insert(
        "part_id".to_owned(),
        serde_roundtrip::Value::Str(part_id.to_owned()),
    );
    map.insert("paragraph_id".to_owned(), serde_roundtrip::Value::U64(101));
    map.insert(
        "utf16_start".to_owned(),
        serde_roundtrip::Value::U64(utf16_start),
    );
    map.insert(
        "utf16_end".to_owned(),
        serde_roundtrip::Value::U64(utf16_end),
    );
    serde_roundtrip::Value::Map(map)
}

#[test]
fn deserialize_enforces_comment_thread_id_and_author_identity_invariants() {
    let valid_thread: CommentThreadId =
        serde_roundtrip::try_deserialize(serde_roundtrip::Value::Str("c-42".to_owned()))
            .expect("valid thread id");
    assert_eq!(valid_thread.as_str(), "c-42");

    let oversized_thread = "t".repeat(CommentThreadId::MAX_BYTES + 1);
    for bad_thread in ["", "  ", "a b", "a\nb", "a\x00b", &oversized_thread] {
        let payload = serde_roundtrip::Value::Str(bad_thread.to_owned());
        assert!(
            serde_roundtrip::try_deserialize::<CommentThreadId>(payload).is_err(),
            "expected CommentThreadId deserialize({bad_thread:?}) to fail"
        );
    }

    let valid_author: AuthorIdentity =
        serde_roundtrip::try_deserialize(author_payload("  Jane Doe  ", "  JD  "))
            .expect("valid trimmed author");
    assert_eq!(valid_author.name, "Jane Doe");
    assert_eq!(valid_author.initials, "JD");

    let max_trimmed_name = "a".repeat(AuthorIdentity::MAX_NAME_BYTES);
    let padded_valid_name = format!("   {max_trimmed_name}   ");
    let padded_author: AuthorIdentity =
        serde_roundtrip::try_deserialize(author_payload(&padded_valid_name, "AA"))
            .expect("padded 256-byte trimmed name should deserialize");
    assert_eq!(padded_author.name, max_trimmed_name);
    let padded_oversized_name = format!("   {}   ", "a".repeat(AuthorIdentity::MAX_NAME_BYTES + 1));
    assert!(
        serde_roundtrip::try_deserialize::<AuthorIdentity>(author_payload(
            &padded_oversized_name,
            "AA"
        ))
        .is_err(),
        "padded >256-byte trimmed name must fail"
    );

    let oversized_name = "a".repeat(AuthorIdentity::MAX_NAME_BYTES + 1);
    for bad_name in [
        "",
        "  ",
        "\u{00A0} ",
        "Alice\n",
        "Bob\x00",
        "Eve\t",
        &oversized_name,
    ] {
        assert!(
            serde_roundtrip::try_deserialize::<AuthorIdentity>(author_payload(bad_name, "A"))
                .is_err(),
            "expected AuthorIdentity deserialize with name {bad_name:?} to fail"
        );
    }

    let oversized_initials = "a".repeat(AuthorIdentity::MAX_INITIALS_BYTES + 1);
    for bad_initials in [
        "A\x07",
        "AB\n",
        "A\tB",
        "\x00",
        &oversized_initials,
        "🦀🦀🦀🦀🦀",
    ] {
        assert!(
            serde_roundtrip::try_deserialize::<AuthorIdentity>(author_payload(
                "Alice",
                bad_initials
            ))
            .is_err(),
            "expected AuthorIdentity deserialize with initials {bad_initials:?} to fail"
        );
    }
}

#[test]
fn deserialize_enforces_markup_filter_and_comment_anchor_span_invariants() {
    use std::collections::BTreeMap;

    for (comment_id, part_id, start, end) in [
        ("", "word/document.xml", 0, 5),
        ("  ", "word/document.xml", 0, 5),
        ("c 1", "word/document.xml", 0, 5),
        ("c\x001", "word/document.xml", 0, 5),
        ("17", "../secret.xml", 0, 5),
        ("17", "word/document.xml", 10, 5),
    ] {
        let payload = anchor_payload(comment_id, part_id, start, end);
        assert!(
            serde_roundtrip::try_deserialize::<CommentAnchorSpan>(payload).is_err(),
            "expected CommentAnchorSpan deserialize({comment_id:?}, {part_id:?}, {start}, {end}) to fail"
        );
    }

    let oversized_comment_id = "c".repeat(CommentThreadId::MAX_BYTES + 1);
    assert!(
        serde_roundtrip::try_deserialize::<CommentAnchorSpan>(anchor_payload(
            &oversized_comment_id,
            "word/document.xml",
            0,
            1
        ))
        .is_err()
    );

    let oversized_author = "a".repeat(AuthorIdentity::MAX_NAME_BYTES + 1);
    for bad_author in ["Bob\x00", "Carol\n", &oversized_author] {
        let mut map = BTreeMap::new();
        map.insert(
            "show_insertions_deletions".to_owned(),
            serde_roundtrip::Value::Bool(true),
        );
        map.insert(
            "show_formatting".to_owned(),
            serde_roundtrip::Value::Bool(true),
        );
        map.insert(
            "show_comments".to_owned(),
            serde_roundtrip::Value::Bool(true),
        );
        map.insert(
            "hidden_authors".to_owned(),
            serde_roundtrip::Value::Seq(vec![serde_roundtrip::Value::Str(bad_author.to_owned())]),
        );
        assert!(
            serde_roundtrip::try_deserialize::<MarkupFilter>(serde_roundtrip::Value::Map(map))
                .is_err(),
            "expected MarkupFilter deserialize with hidden author {bad_author:?} to fail"
        );
    }
}
