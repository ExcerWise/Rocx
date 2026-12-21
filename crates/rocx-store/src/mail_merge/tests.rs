use std::collections::BTreeMap;

use rocx_contracts::{PartId, ResourceLimits};

use super::{
    AddressBlockArgs, GreetingLineArgs, MailMergeBatchOptions, MailMergeDataSourceKind,
    MailMergeDataType, MailMergeDataset, MailMergeDestination, MailMergeError,
    MailMergeFieldMapData, MailMergeMainDocType, MailMergeOdso, MailMergeSettings,
    assemble_address_block, assemble_greeting_line, format_merge_field_with_affixes,
    materialize_mail_merge_separate_docx, materialize_mail_merge_single_docx,
    read_mail_merge_settings, resolve_merge_field_in_record, write_mail_merge_settings,
};
use crate::namespaces::WML_NS;
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, REL_TYPE_HEADER,
    REL_TYPE_OFFICE_DOCUMENT, write_zip_deterministic,
};
use crate::package::OoxmlPackage;
use crate::package_edit::validate_package_invariants;
use crate::revision_view::project_final_paragraph_text;
use crate::tree::OoxmlNode;

fn docx_with_body_xml(body_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>{body_xml}</w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

fn all_body_paragraph_texts(pkg: &OoxmlPackage) -> Vec<String> {
    let mut out = Vec::new();
    for node in &pkg.main_part().root.children {
        let Some(body) = node.as_element() else {
            continue;
        };
        collect_para_texts(body, &mut out);
    }
    out
}

fn collect_para_texts(elem: &crate::tree::OoxmlElement, out: &mut Vec<String>) {
    if elem.is_wml("p") {
        out.push(project_final_paragraph_text(elem));
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_para_texts(ce, out);
        }
    }
}

#[test]
fn settings_xml_mail_merge_round_trip_and_strip() {
    let mut pkg = OoxmlPackage::new_blank();
    assert!(read_mail_merge_settings(&pkg).is_none());

    let settings = MailMergeSettings {
        main_document_type: MailMergeMainDocType::FormLetters,
        link_to_query: false,
        data_type: MailMergeDataType::TextFile,
        default_sql: false,
        do_not_suppress_blank_lines: true,
        destination: Some(MailMergeDestination::NewDocument),
        mail_as_attachment: false,
        view_merged_data: true,
        active_record: Some(2),
        check_errors: Some(1),
        connect_string: Some("Provider=InertTest;Data Source=local.csv".to_owned()),
        query: Some("SELECT * FROM [local.csv]".to_owned()),
        data_source_rel_id: None,
        header_source_rel_id: None,
        address_field_name: Some("Email".to_owned()),
        mail_subject: Some("Hello".to_owned()),
        odso: Some(MailMergeOdso {
            udl: None,
            table: Some("contacts".to_owned()),
            src_rel_id: None,
            col_delim: Some(44),
            first_row_header: Some(true),
            field_map_data: vec![MailMergeFieldMapData {
                map_type: Some("dbColumn".to_owned()),
                canonical_name: Some("First Name".to_owned()),
                mapped_name: Some("first_name".to_owned()),
                column: Some(0),
                lid: Some("1033".to_owned()),
                dynamic_address: Some(0),
            }],
        }),
    };
    write_mail_merge_settings(&mut pkg, Some(&settings)).unwrap();
    validate_package_invariants(&pkg).unwrap();

    let bytes = pkg.to_bytes().unwrap();
    let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let read_back = read_mail_merge_settings(&reloaded).expect("mailMerge present");
    assert_eq!(read_back, settings);

    let mut stripped = reloaded;
    write_mail_merge_settings(&mut stripped, None).unwrap();
    validate_package_invariants(&stripped).unwrap();
    assert!(read_mail_merge_settings(&stripped).is_none());
}

#[test]
fn csv_rfc4180_and_json_parsing_respects_bounds() {
    let csv = "\u{FEFF}first_name;last_name;note\r\n\"Ada\";\"Lovelace\";\"Hello; \"\"world\"\"\"\r\nGrace;Hopper;\r\n";
    let ds = MailMergeDataset::parse_csv(csv.as_bytes(), None, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(ds.source_kind, MailMergeDataSourceKind::Csv);
    assert_eq!(ds.headers, vec!["first_name", "last_name", "note"]);
    assert_eq!(ds.rows.len(), 2);
    assert_eq!(ds.rows[0][2], "Hello; \"world\"");
    assert_eq!(ds.rows[1][2], "");

    let json = br#"[{"first_name":"Ada","age":36,"vip":true},{"first_name":"Grace","note":null}]"#;
    let jds = MailMergeDataset::parse_json(json, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(jds.source_kind, MailMergeDataSourceKind::Json);
    assert_eq!(jds.headers, vec!["age", "first_name", "vip", "note"]);
    assert_eq!(jds.rows[0], vec!["36", "Ada", "true", ""]);
    assert_eq!(jds.rows[1], vec!["", "Grace", "", ""]);

    let tight = ResourceLimits {
        max_part_bytes: 16,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        MailMergeDataset::parse_csv(csv.as_bytes(), None, &tight),
        Err(MailMergeError::LimitExceeded(_))
    ));
    let single_obj =
        MailMergeDataset::parse_json(br#"{"First Name":"Ada","active":true,"score":42}"#, &ResourceLimits::DEFAULT)
            .unwrap();
    assert_eq!(single_obj.source_kind, MailMergeDataSourceKind::Json);
    assert_eq!(single_obj.rows.len(), 1);
    assert_eq!(single_obj.headers, vec!["First Name", "active", "score"]);
    assert_eq!(single_obj.rows[0], vec!["Ada", "true", "42"]);

    assert!(matches!(
        MailMergeDataset::parse_json(br#"{"a":{"nested":1}}"#, &ResourceLimits::DEFAULT),
        Err(MailMergeError::InvalidData(_))
    ));
    assert!(matches!(
        MailMergeDataset::parse_json(br#"{"a":[1,2]}"#, &ResourceLimits::DEFAULT),
        Err(MailMergeError::InvalidData(_))
    ));
    assert!(matches!(
        MailMergeDataset::parse_json(br#"{}"#, &ResourceLimits::DEFAULT),
        Err(MailMergeError::InvalidData(_))
    ));
    assert!(matches!(
        MailMergeDataset::parse_json(br#"42"#, &ResourceLimits::DEFAULT),
        Err(MailMergeError::InvalidData(_))
    ));
    assert!(matches!(
        MailMergeDataset::parse_json(br#"[{"a":{"nested":1}}]"#, &ResourceLimits::DEFAULT),
        Err(MailMergeError::InvalidData(_))
    ));
}

fn build_test_xlsx(entries: &[(&str, &str)]) -> Vec<u8> {
    let owned: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.as_bytes()))
        .collect();
    write_zip_deterministic(&owned).unwrap()
}

#[test]
fn mail_merge_source_kind_serde_names_include_xlsx_and_odbc() {
    assert_eq!(
        serde_json::to_string(&MailMergeDataSourceKind::Xlsx).unwrap(),
        r#""xlsx""#
    );
    assert_eq!(
        serde_json::to_string(&MailMergeDataSourceKind::Odbc).unwrap(),
        r#""odbc""#
    );
    assert_eq!(
        serde_json::from_str::<MailMergeDataSourceKind>(r#""xlsx""#).unwrap(),
        MailMergeDataSourceKind::Xlsx
    );
    assert_eq!(
        serde_json::from_str::<MailMergeDataSourceKind>(r#""odbc""#).unwrap(),
        MailMergeDataSourceKind::Odbc
    );
}

#[test]
fn xlsx_parsing_covers_types_sparse_refs_multi_sheet_and_limits() {
    let workbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="People" sheetId="1" r:id="rId1"/>
    <sheet name="Orders" sheetId="2" r:id="rId2"/>
    <sheet name="Empty" sheetId="3" r:id="rId3"/>
  </sheets>
</workbook>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="/xl/worksheets/sheet2.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet3.xml"/>
</Relationships>"#;
    let shared = r#"<?xml version="1.0" encoding="UTF-8"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="4" uniqueCount="4">
  <si><t>Full Name</t></si>
  <si><r><t>Ada </t></r><r><t>Lovelace &amp; Co</t></r><rPh sb="0" eb="1"><t>IGNORED</t></rPh></si>
  <si><t>Status</t></si>
  <si><t>Région</t></si>
</sst>"#;
    let sheet1 = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="s"><v>0</v></c>
      <c r="B1" t="inlineStr"><is><t>Active</t></is></c>
      <c r="C1" t="s"><v>2</v></c>
      <c r="D1" t="inlineStr"><is><r><t>Score</t></r></is></c>
      <c r="E1" t="s"><v>3</v></c>
    </row>
    <row r="2">
      <c r="A2" t="s"><v>1</v></c>
      <c r="B2" t="b"><v>1</v></c>
      <c r="C2" t="str"><v>VIP</v></c>
      <c r="D2"><v>98.5</v></c>
      <c r="E2" t="inlineStr"><is><t>Zürich</t></is></c>
      <c r="F2" t="inlineStr"><is><t>TruncatedExtra</t></is></c>
    </row>
    <row r="3"></row>
    <row r="4">
      <c r="A4" t="inlineStr"><is><t>Grace</t></is></c>
      <c r="B4" t="b"><v>0</v></c>
      <c r="D4"><v>42</v></c>
    </row>
  </sheetData>
</worksheet>"#;
    let sheet2 = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>Order ID</t></is></c><c r="C1" t="inlineStr"><is><t>Paid</t></is></c></row>
    <row r="2"><c r="A2" t="str"><v>ORD-100</v></c><c r="C2" t="b"><v>true</v></c></row>
  </sheetData>
</worksheet>"#;
    let sheet3 = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#;

    let xlsx_bytes = build_test_xlsx(&[
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/sharedStrings.xml", shared),
        ("xl/worksheets/sheet1.xml", sheet1),
        ("xl/worksheets/sheet2.xml", sheet2),
        ("xl/worksheets/sheet3.xml", sheet3),
    ]);

    let sheets = MailMergeDataset::list_xlsx_sheets(&xlsx_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(sheets, vec!["People", "Orders", "Empty"]);

    let ds1 = MailMergeDataset::parse_xlsx(&xlsx_bytes, None, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(ds1.source_kind, MailMergeDataSourceKind::Xlsx);
    assert_eq!(
        ds1.headers,
        vec!["Full Name", "Active", "Status", "Score", "Région"]
    );
    assert_eq!(ds1.rows.len(), 2);
    assert_eq!(
        ds1.rows[0],
        vec!["Ada Lovelace & Co", "true", "VIP", "98.5", "Zürich"]
    );
    assert_eq!(ds1.rows[1], vec!["Grace", "false", "", "42", ""]);

    let ds2 =
        MailMergeDataset::parse_xlsx(&xlsx_bytes, Some("Orders"), &ResourceLimits::DEFAULT)
            .unwrap();
    assert_eq!(ds2.headers, vec!["Order ID", "", "Paid"]);
    assert_eq!(ds2.rows, vec![vec!["ORD-100", "", "true"]]);

    assert!(matches!(
        MailMergeDataset::parse_xlsx(&xlsx_bytes, Some("Missing"), &ResourceLimits::DEFAULT),
        Err(MailMergeError::InvalidData(_))
    ));
    assert!(matches!(
        MailMergeDataset::parse_xlsx(&xlsx_bytes, Some("Empty"), &ResourceLimits::DEFAULT),
        Err(MailMergeError::InvalidData(_))
    ));
    assert!(matches!(
        MailMergeDataset::parse_xlsx(b"not a zip file", None, &ResourceLimits::DEFAULT),
        Err(MailMergeError::InvalidData(_))
    ));
    assert!(matches!(
        MailMergeDataset::list_xlsx_sheets(b"not a zip file", &ResourceLimits::DEFAULT),
        Err(MailMergeError::InvalidData(_))
    ));
}

#[test]
fn xlsx_without_shared_strings_handles_aa_column_and_rejects_external_rel_and_zip_bomb() {
    let workbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Only" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#;
    let sheet1 = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>Name</t></is></c><c r="AA1" t="inlineStr"><is><t>ColAA</t></is></c></row>
    <row r="2"><c r="A2" t="inlineStr"><is><t>Ada</t></is></c><c r="AA2"><v>7</v></c></row>
  </sheetData>
</worksheet>"#;
    let bytes = build_test_xlsx(&[
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/worksheets/sheet1.xml", sheet1),
    ]);
    let ds = MailMergeDataset::parse_xlsx(&bytes, None, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(ds.headers.len(), 27);
    assert_eq!(ds.headers[0], "Name");
    assert_eq!(ds.headers[26], "ColAA");
    assert_eq!(ds.rows[0][26], "7");

    // External relationship must be rejected
    let ext_rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" TargetMode="External" Target="https://example.com/evil.xml"/>
</Relationships>"#;
    let ext_bytes = build_test_xlsx(&[
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", ext_rels),
    ]);
    assert!(matches!(
        MailMergeDataset::parse_xlsx(&ext_bytes, None, &ResourceLimits::DEFAULT),
        Err(MailMergeError::InvalidData(_))
    ));

    // Traversal relationship must be rejected
    let trav_rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Target="../../etc/passwd"/>
</Relationships>"#;
    let trav_bytes = build_test_xlsx(&[
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", trav_rels),
    ]);
    assert!(matches!(
        MailMergeDataset::parse_xlsx(&trav_bytes, None, &ResourceLimits::DEFAULT),
        Err(MailMergeError::InvalidData(_))
    ));

    // Compression ratio zip-bomb check
    let repetitive = format!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>{}</t></is></c></row></sheetData></worksheet>"#,
        "A".repeat(20_000)
    );
    let bomb_bytes = build_test_xlsx(&[
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/worksheets/sheet1.xml", &repetitive),
    ]);
    let tight_ratio = ResourceLimits {
        inflate_ratio_floor_bytes: 1_024,
        max_inflate_ratio: 2,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        MailMergeDataset::parse_xlsx(&bomb_bytes, None, &tight_ratio),
        Err(MailMergeError::LimitExceeded(_))
    ));
}

#[test]
fn merge_field_affixes_address_block_and_greeting_line_work() {
    assert_eq!(
        format_merge_field_with_affixes("", Some("Mr. "), Some("!"), false),
        ""
    );
    assert_eq!(
        format_merge_field_with_affixes("Ada", Some("Hello "), Some("!"), false),
        "Hello Ada!"
    );

    let mut rec = BTreeMap::new();
    rec.insert("f_name".to_owned(), "Ada".to_owned());
    rec.insert("l_name".to_owned(), "Lovelace".to_owned());
    rec.insert("street1".to_owned(), "10 Downing St".to_owned());
    rec.insert("city".to_owned(), "London".to_owned());
    rec.insert("zip".to_owned(), "SW1A 2AA".to_owned());
    rec.insert("country".to_owned(), "United Kingdom".to_owned());
    let maps = vec![
        MailMergeFieldMapData {
            canonical_name: Some("First Name".to_owned()),
            mapped_name: Some("f_name".to_owned()),
            ..Default::default()
        },
        MailMergeFieldMapData {
            canonical_name: Some("Last Name".to_owned()),
            mapped_name: Some("l_name".to_owned()),
            ..Default::default()
        },
        MailMergeFieldMapData {
            canonical_name: Some("Address 1".to_owned()),
            mapped_name: Some("street1".to_owned()),
            ..Default::default()
        },
        MailMergeFieldMapData {
            canonical_name: Some("City".to_owned()),
            mapped_name: Some("city".to_owned()),
            ..Default::default()
        },
        MailMergeFieldMapData {
            canonical_name: Some("Postal Code".to_owned()),
            mapped_name: Some("zip".to_owned()),
            ..Default::default()
        },
        MailMergeFieldMapData {
            canonical_name: Some("Country or Region".to_owned()),
            mapped_name: Some("country".to_owned()),
            ..Default::default()
        },
    ];

    assert_eq!(
        resolve_merge_field_in_record(&rec, &maps, "First Name", true).as_deref(),
        Some("Ada")
    );
    let addr = assemble_address_block(
        &rec,
        &maps,
        &AddressBlockArgs {
            country_inclusion: 1,
            omit_country_if_same: true,
            excluded_country: Some("United Kingdom".to_owned()),
            ..Default::default()
        },
    );
    assert_eq!(addr, "Ada Lovelace\n10 Downing St\nLondon, SW1A 2AA");

    let greet = assemble_greeting_line(&rec, &maps, &GreetingLineArgs::default());
    assert_eq!(greet, "Dear Ada Lovelace,");

    let empty_rec = BTreeMap::new();
    assert_eq!(
        assemble_greeting_line(&empty_rec, &maps, &GreetingLineArgs::default()),
        "Dear Sir or Madam,"
    );
}

#[test]
fn batch_single_and_separate_docx_evaluate_skipif_nextif_next_and_strip_settings() {
    let body_clean = r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> SKIPIF </w:instrText></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> MERGEFIELD Status </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:instrText xml:space="preserve"> = &quot;Inactive&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
            <w:p><w:fldSimple w:instr="GREETINGLINE \e &quot;Dear Guest,&quot;"/></w:p>
            <w:p><w:fldSimple w:instr="MERGEFIELD FirstName \b &quot;Name: &quot;"/><w:r><w:t xml:space="preserve"> (#</w:t></w:r><w:fldSimple w:instr="MERGEREC"/><w:r><w:t>/</w:t></w:r><w:fldSimple w:instr="MERGESEQ"/><w:r><w:t>)</w:t></w:r></w:p>
            <w:p><w:fldSimple w:instr="ADDRESSBLOCK"/></w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>"#;
    let mut template = docx_with_body_xml(body_clean);
    write_mail_merge_settings(&mut template, Some(&MailMergeSettings::default())).unwrap();

    let ds = MailMergeDataset::from_records(
        vec![
            "FirstName".to_owned(),
            "LastName".to_owned(),
            "Status".to_owned(),
            "City".to_owned(),
        ],
        vec![
            vec![
                "Ada".to_owned(),
                "Lovelace".to_owned(),
                "Active".to_owned(),
                "London".to_owned(),
            ],
            vec![
                "SkipMe".to_owned(),
                "Nobody".to_owned(),
                "Inactive".to_owned(),
                "Nowhere".to_owned(),
            ],
            vec![
                "Grace".to_owned(),
                "Hopper".to_owned(),
                "Active".to_owned(),
                "New York".to_owned(),
            ],
        ],
        MailMergeDataSourceKind::InMemory,
        &ResourceLimits::DEFAULT,
    )
    .unwrap();

    let single =
        materialize_mail_merge_single_docx(&template, &ds, &MailMergeBatchOptions::default())
            .unwrap();
    assert_eq!(single.total_records, 3);
    assert_eq!(single.merged_records, 2);
    assert_eq!(single.skipped_records, 1);
    assert!(read_mail_merge_settings(&single.package).is_none());
    validate_package_invariants(&single.package).unwrap();

    let texts = all_body_paragraph_texts(&single.package);
    let joined = texts.join("\n");
    assert!(joined.contains("Name: Ada (#1/1)"));
    assert!(joined.contains("Name: Grace (#3/2)"));
    assert!(!joined.contains("SkipMe"));

    let separate =
        materialize_mail_merge_separate_docx(&template, &ds, &MailMergeBatchOptions::default())
            .unwrap();
    assert_eq!(separate.merged_records, 2);
    assert_eq!(separate.records[0].record_number, 1);
    assert_eq!(separate.records[0].merge_seq, 1);
    assert_eq!(separate.records[1].record_number, 3);
    assert_eq!(separate.records[1].merge_seq, 2);
    for rec in &separate.records {
        let (pkg, _) = OoxmlPackage::from_bytes(&rec.docx_bytes, &ResourceLimits::DEFAULT).unwrap();
        validate_package_invariants(&pkg).unwrap();
        assert!(read_mail_merge_settings(&pkg).is_none());
    }
}

#[test]
fn next_and_nextif_advance_records_across_labels_and_clone_headers() {
    let mut template = docx_with_body_xml(
        r#"<w:tbl><w:tr>
              <w:tc><w:p><w:fldSimple w:instr="MERGEFIELD Name"/></w:p></w:tc>
              <w:tc><w:p><w:fldSimple w:instr="NEXT"/><w:fldSimple w:instr="MERGEFIELD Name"/></w:p></w:tc>
            </w:tr></w:tbl><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>"#,
    );
    // Add a header with MERGEFIELD to test per-section header cloning
    let hdr_id = PartId::new("word/header1.xml").unwrap();
    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:fldSimple w:instr="MERGEFIELD Batch"/></w:p></w:hdr>"#
    );
    let hdr_root = crate::read_xml_bounded(hdr_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let hdr_part = crate::build_ooxml_part(
        hdr_id.clone(),
        CONTENT_TYPE_HEADER,
        &hdr_root,
        &mut crate::WarningCollector::new(8),
    )
    .unwrap();
    crate::package_edit::ensure_part(&mut template, hdr_part).unwrap();
    let main_id = template.main_part_id().clone();
    let rid = crate::package_edit::add_relationship(
        &mut template,
        Some(&main_id),
        REL_TYPE_HEADER,
        "header1.xml",
        crate::TargetMode::Internal,
    )
    .unwrap();
    // attach headerReference to sectPr
    let mut main = template.main_part().clone();
    let builder = crate::ops::WmlBuilder::for_part(&main);
    let mut alloc = crate::tree::NodeIdAllocator::from_part(&main);
    let href = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        crate::tree::NodeKind::Generic,
        "headerReference",
        vec![
            builder.attr("type", "default"),
            crate::tree::OoxmlAttribute::new(
                crate::XmlNamespace::Rels,
                "id",
                Some(std::sync::Arc::from("r")),
                rid.as_str(),
            ),
        ],
        Vec::new(),
    ));
    let mut root_kids = main.root.children.to_vec();
    if let Some(body) = root_kids[0].as_element() {
        let body_kids: Vec<OoxmlNode> = body
            .children
            .iter()
            .map(|n| {
                if let Some(el) = n.as_element()
                    && el.is_wml("sectPr")
                {
                    let mut sk = vec![href.clone()];
                    sk.extend(el.children.iter().cloned());
                    OoxmlNode::Element(el.with_children(sk))
                } else {
                    n.clone()
                }
            })
            .collect();
        root_kids[0] = OoxmlNode::Element(body.with_children(body_kids));
    }
    main.root = main.root.with_children(root_kids);
    crate::package_edit::ensure_part(&mut template, main).unwrap();

    let ds = MailMergeDataset::from_records(
        vec!["Name".to_owned(), "Batch".to_owned()],
        vec![
            vec!["Alice".to_owned(), "B1".to_owned()],
            vec!["Bob".to_owned(), "B1".to_owned()],
            vec!["Carol".to_owned(), "B2".to_owned()],
        ],
        MailMergeDataSourceKind::InMemory,
        &ResourceLimits::DEFAULT,
    )
    .unwrap();

    let single =
        materialize_mail_merge_single_docx(&template, &ds, &MailMergeBatchOptions::default())
            .unwrap();
    assert_eq!(single.merged_records, 2);
    validate_package_invariants(&single.package).unwrap();
    let texts = all_body_paragraph_texts(&single.package).join(" | ");
    assert!(texts.contains("Alice"));
    assert!(texts.contains("Bob"));
    assert!(texts.contains("Carol"));
}

#[test]
fn nextif_advances_only_when_condition_holds() {
    let template = docx_with_body_xml(
        r#"<w:p><w:fldSimple w:instr="MERGEFIELD Name"/><w:r><w:t>:</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> NEXTIF </w:instrText></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> MERGEFIELD Advance </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:instrText xml:space="preserve"> = &quot;yes&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:fldSimple w:instr="MERGEFIELD Name"/></w:p><w:sectPr/>"#,
    );
    let ds = MailMergeDataset::from_records(
        vec!["Name".to_owned(), "Advance".to_owned()],
        vec![
            vec!["One".to_owned(), "yes".to_owned()],
            vec!["Two".to_owned(), "no".to_owned()],
            vec!["Three".to_owned(), "no".to_owned()],
        ],
        MailMergeDataSourceKind::InMemory,
        &ResourceLimits::DEFAULT,
    )
    .unwrap();
    let res =
        materialize_mail_merge_separate_docx(&template, &ds, &MailMergeBatchOptions::default())
            .unwrap();
    assert_eq!(res.merged_records, 2);
    let (p1, _) =
        OoxmlPackage::from_bytes(&res.records[0].docx_bytes, &ResourceLimits::DEFAULT).unwrap();
    let (p2, _) =
        OoxmlPackage::from_bytes(&res.records[1].docx_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(all_body_paragraph_texts(&p1)[0], "One:Two");
    assert_eq!(all_body_paragraph_texts(&p2)[0], "Three:Three");
}

#[test]
fn batch_materialization_evaluates_numeric_date_and_star_switches_like_layout_preview() {
    let template = docx_with_body_xml(
        r#"<w:p><w:fldSimple w:instr="MERGEFIELD Amount \# &quot;$#,##0.00&quot;"/></w:p>
            <w:p><w:fldSimple w:instr="MERGEFIELD Joined \@ &quot;MMM d, yyyy&quot;"/></w:p>
            <w:p><w:fldSimple w:instr="MERGEFIELD Name \* Caps"/></w:p>
            <w:p><w:fldSimple w:instr="MERGEREC \* ROMAN"/><w:r><w:t>:</w:t></w:r><w:fldSimple w:instr="MERGESEQ \* CardText"/><w:r><w:t>:</w:t></w:r><w:fldSimple w:instr="MERGEREC \* Ordinal"/><w:r><w:t>:</w:t></w:r><w:fldSimple w:instr="MERGESEQ \# &quot;000&quot;"/></w:p>
            <w:sectPr/>"#,
    );
    let ds = MailMergeDataset::from_records(
        vec!["Name".to_owned(), "Amount".to_owned(), "Joined".to_owned()],
        vec![
            vec![
                "ada lovelace".to_owned(),
                "1234.5".to_owned(),
                "2026-11-05".to_owned(),
            ],
            vec![
                "grace hopper".to_owned(),
                "42".to_owned(),
                "2024-02-29T14:05:09Z".to_owned(),
            ],
        ],
        MailMergeDataSourceKind::InMemory,
        &ResourceLimits::DEFAULT,
    )
    .unwrap();
    let res =
        materialize_mail_merge_separate_docx(&template, &ds, &MailMergeBatchOptions::default())
            .unwrap();
    assert_eq!(res.merged_records, 2);
    let (p1, _) =
        OoxmlPackage::from_bytes(&res.records[0].docx_bytes, &ResourceLimits::DEFAULT).unwrap();
    let (p2, _) =
        OoxmlPackage::from_bytes(&res.records[1].docx_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(
        all_body_paragraph_texts(&p1),
        vec!["$1,234.50", "Nov 5, 2026", "Ada Lovelace", "I:One:1st:001"]
    );
    assert_eq!(
        all_body_paragraph_texts(&p2),
        vec!["$42.00", "Feb 29, 2024", "Grace Hopper", "II:Two:2nd:002"]
    );
}

#[test]
fn unrelated_if_page_field_remains_untouched_during_mail_merge() {
    let template = docx_with_body_xml(
        r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> IF </w:instrText></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:instrText xml:space="preserve"> = &quot;1&quot; &quot;Cover&quot; &quot;Body&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
            <w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> IF </w:instrText></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> MERGEFIELD Tier </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:instrText xml:space="preserve"> = &quot;VIP&quot; &quot;Gold&quot; &quot;Std&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
            <w:sectPr/>"#,
    );
    let ds = MailMergeDataset::from_records(
        vec!["Tier".to_owned()],
        vec![vec!["VIP".to_owned()]],
        MailMergeDataSourceKind::InMemory,
        &ResourceLimits::DEFAULT,
    )
    .unwrap();
    let res =
        materialize_mail_merge_separate_docx(&template, &ds, &MailMergeBatchOptions::default())
            .unwrap();
    let (p1, _) =
        OoxmlPackage::from_bytes(&res.records[0].docx_bytes, &ResourceLimits::DEFAULT).unwrap();
    validate_package_invariants(&p1).unwrap();
    let main = p1.main_part();
    let body = main
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .unwrap();
    let p0 = body
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("p"))
        .unwrap();
    // First paragraph still preserves its IF/PAGE fldChar nodes intact!
    let has_fld_char = p0.children.iter().any(|n| {
        n.as_element().is_some_and(|r| {
            r.children
                .iter()
                .any(|c| c.as_element().is_some_and(|e| e.is_wml("fldChar")))
        })
    });
    assert!(
        has_fld_char,
        "unrelated IF {{ PAGE }} field must not be flattened"
    );
    assert_eq!(all_body_paragraph_texts(&p1)[1], "Gold");
}

#[test]
fn unspaced_comparison_operators_work_in_nextif_and_skipif() {
    let template = docx_with_body_xml(
        r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> SKIPIF </w:instrText></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> MERGEFIELD Status </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:instrText xml:space="preserve">=&quot;Inactive&quot;</w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:fldSimple w:instr="MERGEFIELD Name"/><w:fldSimple w:instr="NEXTIF 10&gt;=5"/><w:r><w:t>+</w:t></w:r><w:fldSimple w:instr="MERGEFIELD Name"/></w:p><w:sectPr/>"#,
    );
    let ds = MailMergeDataset::from_records(
        vec!["Name".to_owned(), "Status".to_owned()],
        vec![
            vec!["SkipMe".to_owned(), "Inactive".to_owned()],
            vec!["Ada".to_owned(), "Active".to_owned()],
            vec!["Bob".to_owned(), "Active".to_owned()],
        ],
        MailMergeDataSourceKind::InMemory,
        &ResourceLimits::DEFAULT,
    )
    .unwrap();
    let res =
        materialize_mail_merge_separate_docx(&template, &ds, &MailMergeBatchOptions::default())
            .unwrap();
    assert_eq!(res.skipped_records, 1);
    assert_eq!(res.merged_records, 1);
    let (p1, _) =
        OoxmlPackage::from_bytes(&res.records[0].docx_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(all_body_paragraph_texts(&p1)[0], "Ada+Bob");
}
