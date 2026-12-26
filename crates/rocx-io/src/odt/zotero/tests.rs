use rocx_contracts::{
    ImportWarningKind, ResourceLimits, ZoteroDocumentPrefs, ZoteroStyledRun,
};
use rocx_store::{
    LifecycleOp, OoxmlPackage, StoryScope, TransactionOptions, TreeDocOp, TreePackageStore,
    read_zotero_document_prefs, scan_zotero_citations,
};

use crate::odt::package::{
    ODF_META_NS, ODF_OFFICE_NS, ODF_TEXT_NS, OdtWriteEntry, write_odt_zip,
};
use crate::odt::{export_document_to_odt, import_odt_to_package};
use crate::{CancellationToken, ExportContext, ExportOptions, ImportOptions};

use super::{
    addin_instr_to_odt_ref_mark_name, normalize_zotero_pref_for_odt,
    normalize_zotero_pref_for_ooxml, odt_ref_mark_name_to_addin,
};

#[test]
fn pref_field_type_and_ref_mark_name_round_trip() {
    let word_pref =
        r#"<data data-version="3"><session id="abc"/><pref name="fieldType" value="Field"/></data>"#;
    let odt_pref = normalize_zotero_pref_for_odt(word_pref);
    assert!(odt_pref.contains(r#"value="ReferenceMark""#));
    assert_eq!(normalize_zotero_pref_for_ooxml(&odt_pref), word_pref);

    let instr = r#"ADDIN ZOTERO_ITEM CSL_CITATION {"citationID":"c1"}"#;
    let mark = addin_instr_to_odt_ref_mark_name(instr, 7).expect("ref mark name");
    assert!(mark.starts_with("ZOTERO_ITEM CSL_CITATION "));
    assert!(mark.ends_with(" RND00000007"));
    assert_eq!(odt_ref_mark_name_to_addin(&mark), instr);
}

#[test]
fn docx_to_odt_to_docx_preserves_zotero_prefs_and_citation_fields() {
    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    let prefs = ZoteroDocumentPrefs {
        session_id: "sess123".to_owned(),
        style_id: "http://www.zotero.org/styles/apa".to_owned(),
        locale: "en-US".to_owned(),
        ..ZoteroDocumentPrefs::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetZoteroDocumentPrefs(Some(prefs)),
            TransactionOptions::interactive(),
        )
        .unwrap();

    let para_id = *store
        .body()
        .index()
        .paragraphs()
        .first()
        .expect("initial paragraph");
    let instr = r#"ADDIN ZOTERO_ITEM CSL_CITATION {"citationID":"c1","properties":{"plainCitation":"(Knuth, 1997)"},"citationItems":[{"id":1,"uris":["http://zotero.org/users/0/items/KNUTH97"],"itemData":{"id":"KNUTH97","type":"book","title":"TAOCP","author":[{"family":"Knuth","given":"Donald"}],"issued":{"date-parts":[[1997]]}}}],"schema":"https://github.com/citation-style-language/schema/raw/master/csl-citation.json"}"#
        .to_owned();
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertZoteroCitation {
                paragraph_id: para_id,
                offset: 0,
                instruction: instr,
                runs: vec![ZoteroStyledRun::plain("(Knuth, 1997)")],
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    let exported = export_document_to_odt(
        &ExportContext {
            package: store.package(),
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export odt");

    let reimported = import_odt_to_package(&exported.bytes, &ImportOptions::default())
        .expect("reimport odt");
    let re_prefs = read_zotero_document_prefs(&reimported.package).expect("zotero prefs kept");
    assert_eq!(re_prefs.style_id, "http://www.zotero.org/styles/apa");
    assert_eq!(re_prefs.session_id, "sess123");

    let re_cits = scan_zotero_citations(&reimported.package);
    assert_eq!(re_cits.len(), 1);
    assert_eq!(re_cits[0].cluster.citation_id, "c1");
}

#[test]
fn odt_legacy_bookmark_zotero_citation_emits_loss_warning() {
    let content_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="{ODF_OFFICE_NS}" xmlns:text="{ODF_TEXT_NS}" xmlns:meta="{ODF_META_NS}" office:version="1.2">
  <office:body><office:text>
    <text:p><text:bookmark-start text:name="ZOTERO_ITEM CSL_CITATION {{}} RNDOLD1"/>(Legacy, 2010)<text:bookmark-end text:name="ZOTERO_ITEM CSL_CITATION {{}} RNDOLD1"/></text:p>
  </office:text></office:body>
</office:document-content>"#
    );
    let bytes = write_odt_zip(
        &[OdtWriteEntry {
            path: "content.xml",
            bytes: content_xml.as_bytes(),
            media_type: "text/xml",
        }],
        &ResourceLimits::DEFAULT,
        &CancellationToken::default(),
    )
    .unwrap();
    let res = import_odt_to_package(&bytes, &ImportOptions::default()).expect("import");
    assert!(res.warnings.iter().any(|w| {
        w.kind == ImportWarningKind::Loss && w.message.contains("Bookmark-encoded Zotero")
    }));
}
