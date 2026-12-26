use rocx_contracts::ResourceLimits;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, PIC_NS,
    REL_TYPE_FOOTNOTES, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, TreePackageStore, WML_NS, WP_NS,
    ops::find_element_in_part, project_final_paragraph_text, write_zip_deterministic,
};

use super::{RtfCodec, export_document_to_rtf, import_rtf_to_package};
use crate::limits::{MAX_RTF_BYTES, MAX_RTF_NESTING_DEPTH};
use crate::{
    CancellationToken, DocumentExporter, DocumentImporter, ExportContext, ExportOptions, FormatId,
    ImportOptions, IoError,
};

const TINY_PNG_BYTES: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn export_ctx(package: &OoxmlPackage) -> ExportContext<'_> {
    ExportContext {
        package,
        layout: None,
        fonts: None,
    }
}

fn png_hex() -> String {
    let mut s = String::with_capacity(TINY_PNG_BYTES.len() * 2);
    for b in TINY_PNG_BYTES {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn collect_para_texts(pkg: &OoxmlPackage) -> Vec<String> {
    let store = TreePackageStore::new(pkg.clone());
    store
        .body()
        .index()
        .paragraphs()
        .iter()
        .filter_map(|pid| find_element_in_part(pkg.main_part(), *pid))
        .map(project_final_paragraph_text)
        .collect()
}

fn assert_rich_rtf_package_content(pkg: &OoxmlPackage, check_rels: bool) {
    let para_texts = collect_para_texts(pkg);
    assert!(
        para_texts
            .iter()
            .any(|t| t.contains("Caf\u{00E9}") && t.contains('\u{1F600}')),
        "expected decoded unicode and emoji in {para_texts:?}"
    );
    for expected in ["Bullet one", "Nested bullet", "Numbered item", "Visit Rocx"] {
        assert!(
            para_texts.iter().any(|t| t.contains(expected)),
            "missing `{expected}` in {para_texts:?}"
        );
    }
    assert!(
        !para_texts
            .iter()
            .any(|t| t.contains("ignored_payload") || t.contains("HYPERLINK")),
        "ignorable destinations must not leak into body text: {para_texts:?}"
    );
    if check_rels {
        assert!(pkg.relationships().all().any(
            |r| r.rel_type == REL_TYPE_HYPERLINK && r.raw_target == "https://example.com/docs"
        ));
        assert!(
            pkg.relationships()
                .all()
                .any(|r| r.rel_type == REL_TYPE_IMAGE)
        );
        assert!(
            pkg.parts()
                .keys()
                .any(|p| p.as_str() == "word/footnotes.xml")
        );
    }
    assert!(
        pkg.raw_parts()
            .keys()
            .any(|p| p.as_str().starts_with("word/media/"))
    );
}

#[test]
fn txt_and_rtf_round_trip_unicode_formatting_tables_and_lists() {
    assert_eq!(DocumentImporter::format(&RtfCodec), FormatId::Rtf);
    assert_eq!(DocumentExporter::format(&RtfCodec), FormatId::Rtf);
    assert!(DocumentImporter::is_lossy(&RtfCodec));
    assert!(DocumentExporter::is_lossy(&RtfCodec));

    let hex_img = png_hex();
    let rtf = format!(
        r#"{{\rtf1\ansi\ansicpg1252\deff0
{{\fonttbl{{\f0\fnil Calibri;}}{{\f1\fmodern Courier New;}}}}
{{\colortbl ;\red31\green78\blue121;\red255\green255\blue0;}}
{{\info{{\title Demo Title}}{{\author Alice}}}}
{{\*\datastore ignored_payload}}
{{\*\xmlnstbl{{\xmlns1 http://example.com}}}}
{{\*\listtable
{{\list\listtemplateid1\listsimple0{{\listlevel\levelnfc23\leveljc0\levelfollow0{{\leveltext\'01\u8226 ?;}}{{\levelnumbers;}}\fi-360\li720}}{{\listlevel\levelnfc23\leveljc0\levelfollow0{{\leveltext\'01o;}}{{\levelnumbers;}}\fi-360\li1440}}\listid1}}
{{\list\listtemplateid2\listsimple0{{\listlevel\levelnfc0\leveljc0\levelfollow0{{\leveltext\'02\'00.;}}{{\levelnumbers\'01;}}\fi-360\li720}}\listid2}}
}}
{{\*\listoverridetable{{\listoverride\listid1\listoverridecount0\ls1}}{{\listoverride\listid2\listoverridecount0\ls2}}}}
\pard\qc\b\i\ul\cf1\highlight2\fs28 Caf\u233? \u-10179?\u-8704? \'93hi\'94 \b0\i0\ul0\cf0\highlight0\fs22 normal\par
\pard\ls1\ilvl0{{\listtext\f0 \u8226?\tab}}Bullet one\par
\pard\ls1\ilvl1{{\listtext\f0 o\tab}}Nested bullet\par
\pard\ls2\ilvl0{{\listtext\f0 1.\tab}}Numbered item\par
\pard{{\field{{\*\fldinst HYPERLINK "https://example.com/docs"}}{{\fldrslt Visit Rocx}}}}\par
\pard See note{{\super\chftn}}{{\footnote\pard\plain Footnote body}}\par
\trowd\cellx2400\cellx4800\pard\intbl Cell A\cell Cell B\cell\row
\pard{{\pict\pngblip\picw1\pich1\picwgoal300\pichgoal300 {hex_img}}}\par
}}"#
    );

    let imported =
        import_rtf_to_package(rtf.as_bytes(), &ImportOptions::default()).expect("import rich rtf");
    assert_eq!(imported.format, FormatId::Rtf);
    assert!(imported.lossy_source);
    imported
        .package
        .validate_invariants()
        .expect("valid imported rtf package");
    assert_rich_rtf_package_content(&imported.package, true);

    let exported =
        export_document_to_rtf(&export_ctx(&imported.package), &ExportOptions::default())
            .expect("export rtf");
    assert_eq!(exported.format, FormatId::Rtf);
    let rtf_str = std::str::from_utf8(&exported.bytes).expect("ascii/utf8 rtf");
    for needle in [
        r"{\rtf1\ansi\ansicpg1252\deff0",
        r"{\fonttbl",
        r"{\colortbl",
        r"{\info",
        r"\u233?",
        r"\u-10179?\u-8704?",
        r"\trowd",
        r"\cell",
        r"\row",
        r"\pngblip",
        "HYPERLINK",
        r"{\footnote",
        r"\listhybrid",
        r"\levelnfc0\levelnfcn0",
        r"{\levelnumbers\'01;}",
    ] {
        assert!(rtf_str.contains(needle), "exported RTF missing `{needle}`");
    }
    assert_eq!(
        rtf_str.matches(r"\levelnfc0\levelnfcn0").count(),
        3,
        "ordered list should emit decimal format at levels 0, 3, and 6 without bullet glyphs"
    );
    let ordered_list_line = rtf_str
        .lines()
        .find(|l| l.contains(r"\levelnfc0\levelnfcn0"))
        .expect("ordered list entry");
    assert!(
        !ordered_list_line.contains(r"\u8226"),
        "ordered RTF list definition must not contain bullet \\u8226"
    );
    assert_eq!(ordered_list_line.matches(r"\listlevel").count(), 9);

    let reimported = import_rtf_to_package(&exported.bytes, &ImportOptions::default())
        .expect("reimport exported rtf");
    assert_rich_rtf_package_content(&reimported.package, true);
}

#[test]
fn rtf_decodes_literal_and_mixed_multibyte_runs_on_first_import() {
    for (input, expected) in [
        (r"{\rtf1\ansi\ansicpg65001 Café}".as_bytes(), "Café"),
        (
            b"{\\rtf1\\ansi\\ansicpg65001 Caf\xc3\\'a9}".as_slice(),
            "Café",
        ),
        (b"{\\rtf1\\ansi\\ansicpg949 \xc7\xd1\xb1\xdb}", "한글"),
        (b"{\\rtf1\\ansi\\ansicpg949 \\'c7\xd1\\'b1\xdb}", "한글"),
        (
            b"{\\rtf1\\ansi{\\fonttbl{\\f0\\fcharset129 Batang;}}\\f0 \xc7\xd1}",
            "한",
        ),
        (b"{\\rtf1\\ansi\\ansicpg65001 \xc3{\\b X}\xa9}", "�X�"),
        (b"{\\rtf1\\ansi\\ansicpg1252 Caf\xe9}", "Café"),
    ] {
        let result = import_rtf_to_package(input, &ImportOptions::default()).unwrap();
        assert_eq!(collect_para_texts(&result.package), vec![expected]);
    }
}

#[test]
fn rtf_literal_queue_handles_ascii_trails_and_enforces_the_text_budget() {
    let input = b"{\\rtf1\\ansi\\ansicpg949 \x81A\\u65?}";
    let parsed = import_rtf_to_package(input, &ImportOptions::default()).unwrap();
    assert_eq!(collect_para_texts(&parsed.package), vec!["갂A"]);

    let mut options = ImportOptions::default();
    options.limits.max_text_chars = 1;
    let over = b"{\\rtf1\\ansi\\ansicpg65001 \xc3\xa9\xc3\xa9\xc3\xa9}";
    assert!(matches!(
        import_rtf_to_package(over, &options),
        Err(IoError::LimitExceeded(_))
    ));
}

#[test]
fn rtf_supports_utf8_codepage_styles_indents_spacing_and_special_escapes() {
    let utf8_rtf = br"{\rtf1\ansi\ansicpg65001\deff0 {\stylesheet{\s1 heading 1;}}\pard\s1 Heading\par\pard\ql\li360\ri180\fi-180\sb120\sa80\pagebb\strike\super x\nosupersub\sub y\nosupersub \emdash\endash\lquote\rquote\ldblquote\rdblquote\bullet\~\_\\\tab\{\}\line\par}";
    let imported =
        import_rtf_to_package(utf8_rtf, &ImportOptions::default()).expect("import styled rtf");
    let texts = collect_para_texts(&imported.package);
    assert_eq!(texts[0], "Heading");
    assert!(texts[1].contains('\u{2014}') && texts[1].contains('\t'));

    let exported =
        export_document_to_rtf(&export_ctx(&imported.package), &ExportOptions::default())
            .expect("export styled rtf");
    let s = std::str::from_utf8(&exported.bytes).expect("utf-8");
    assert!(s.contains("\\outlinelevel0"));
    assert!(s.contains("\\li360"));
    assert!(s.contains("\\strike"));
    assert!(s.contains("\\super"));
    assert!(s.contains("\\sub"));

    let cpg_rtf = br"{\rtf1\ansi\ansicpg65001\deff0 Caf\'c3\'a9}";
    let cpg_pkg = import_rtf_to_package(cpg_rtf, &ImportOptions::default())
        .expect("ansicpg65001")
        .package;
    assert_eq!(collect_para_texts(&cpg_pkg), vec!["Caf\u{00E9}"]);

    let cp949_rtf = br"{\rtf1\ansi\ansicpg949\deff0 \'c7\'d1\'b1\'db}";
    let cp949_pkg = import_rtf_to_package(cp949_rtf, &ImportOptions::default())
        .expect("ansicpg949")
        .package;
    assert_eq!(collect_para_texts(&cp949_pkg), vec!["한글"]);

    let fcharset_rtf =
        br"{\rtf1\ansi\deff0 {\fonttbl{\f0\fcharset129 Batang;}}\f0 \'c7\'d1\'b1\'db}";
    let fcharset_pkg = import_rtf_to_package(fcharset_rtf, &ImportOptions::default())
        .expect("fcharset129")
        .package;
    assert_eq!(collect_para_texts(&fcharset_pkg), vec!["한글"]);
}

#[test]
fn rtf_handles_legacy_pntext_bin_pict_unsupported_blip_and_destination_bounds() {
    let legacy_rtf = br"{\rtf1\ansi {\*\pn\pnlvlblt}\pard{\pntext\f0 *\tab}Legacy Bullet\par{\pict\emfblip aabb}\par{\pict\pngblip\bin4 \x89PNG}\par}";
    let res = import_rtf_to_package(legacy_rtf, &ImportOptions::default())
        .expect("legacy pntext and emfblip handled safely");
    assert!(
        collect_para_texts(&res.package)
            .iter()
            .any(|t| t == "Legacy Bullet")
    );
    assert!(!res.warnings.is_empty());

    let mut many_dest = String::from(r"{\rtf1\ansi ");
    for _ in 0..(crate::limits::MAX_RTF_DESTINATIONS + 5) {
        many_dest.push_str(r"{\*\x}");
    }
    many_dest.push('}');
    assert!(matches!(
        import_rtf_to_package(many_dest.as_bytes(), &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));
}

#[test]
fn rtf_and_txt_reject_hostile_nesting_oversized_and_truncated_pict() {
    let depth = MAX_RTF_NESTING_DEPTH + 2;
    let mut deep_rtf = String::from(r"{\rtf1\ansi ");
    for _ in 0..depth {
        deep_rtf.push_str(r"{\*");
    }
    deep_rtf.push_str("boom");
    for _ in 0..depth {
        deep_rtf.push('}');
    }
    deep_rtf.push('}');
    let err = import_rtf_to_package(deep_rtf.as_bytes(), &ImportOptions::default())
        .expect_err("deep RTF nesting must fail");
    assert!(matches!(err, IoError::LimitExceeded(_) | IoError::Rtf(_)));

    let mut oversized = vec![b' '; MAX_RTF_BYTES + 1];
    oversized[..6].copy_from_slice(br"{\rtf1");
    assert!(matches!(
        import_rtf_to_package(&oversized, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    let truncated_pict_rtf =
        br#"{\rtf1\ansi {\pict\pngblip\picwgoal100\pichgoal100 89504e470}\par Safe text}"#;
    let pict_res = import_rtf_to_package(truncated_pict_rtf, &ImportOptions::default())
        .expect("truncated pict should degrade with warning instead of crashing");
    assert!(
        !pict_res.warnings.is_empty(),
        "truncated pict must emit a diagnostic warning"
    );
    let store = TreePackageStore::new(pict_res.package.clone());
    let texts: Vec<String> = store
        .body()
        .index()
        .paragraphs()
        .iter()
        .filter_map(|pid| find_element_in_part(pict_res.package.main_part(), *pid))
        .map(project_final_paragraph_text)
        .collect();
    assert!(texts.iter().any(|t| t.contains("Safe text")));

    let unpaired_rtf = br"{\rtf1\ansi Bad:\u-10179?end}";
    let unpaired_res = import_rtf_to_package(unpaired_rtf, &ImportOptions::default())
        .expect("unpaired surrogate should replace with U+FFFD");
    assert!(!unpaired_res.warnings.is_empty());
    let u_store = TreePackageStore::new(unpaired_res.package.clone());
    let u_texts: Vec<String> = u_store
        .body()
        .index()
        .paragraphs()
        .iter()
        .filter_map(|pid| find_element_in_part(unpaired_res.package.main_part(), *pid))
        .map(project_final_paragraph_text)
        .collect();
    assert!(u_texts.iter().any(|t| t == "Bad:\u{FFFD}end"));

    // Unsafe hyperlink stripped with warning
    let unsafe_link_rtf =
        br#"{\rtf1\ansi {\field{\*\fldinst HYPERLINK "javascript:alert(1)"}{\fldrslt Click}}}"#;
    let link_res = import_rtf_to_package(unsafe_link_rtf, &ImportOptions::default())
        .expect("unsafe link stripped safely");
    assert!(!link_res.warnings.is_empty());
    assert!(
        !link_res
            .package
            .relationships()
            .all()
            .any(|r| r.rel_type == REL_TYPE_HYPERLINK)
    );

    assert!(matches!(
        import_rtf_to_package(b"not an rtf document", &ImportOptions::default()),
        Err(IoError::Rtf(_))
    ));

    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        import_rtf_to_package(
            br"{\rtf1\ansi hi}",
            &ImportOptions {
                cancel,
                ..ImportOptions::default()
            }
        )
        .unwrap_err(),
        IoError::Cancelled
    );
}

#[test]
fn rtf_handles_multibyte_utf8_in_hyperlink_field_instruction_without_panic() {
    let rtf =
        br"{\rtf1\ansi {\field{\*\fldinst \u233?\u233?\u233?\u233?\u233?}{\fldrslt utf8_safe}}}";
    let res = import_rtf_to_package(rtf, &ImportOptions::default())
        .expect("multi-byte UTF-8 fldinst must not panic");
    let texts = collect_para_texts(&res.package);
    assert!(texts.iter().any(|t| t == "utf8_safe"), "got {texts:?}");
    assert!(
        !res.package
            .relationships()
            .all()
            .any(|r| r.rel_type == REL_TYPE_HYPERLINK)
    );
}

#[test]
fn rtf_ignorable_groups_starting_with_hex_or_control_symbol_do_not_leak() {
    let rtf = br"{\rtf1\ansi Visible{\*\'41hidden}{\*\~hidden2}{\*\\hidden3}{\*\{hidden4}{\*\'e9\'e9}End}";
    let res = import_rtf_to_package(rtf, &ImportOptions::default())
        .expect("ignorable hex/symbol groups must parse cleanly");
    let texts = collect_para_texts(&res.package);
    assert_eq!(texts, vec!["VisibleEnd".to_owned()]);
}

#[test]
fn rtf_rejects_pathological_par_and_tab_counts_upfront() {
    let tight = ImportOptions {
        limits: ResourceLimits {
            max_xml_nodes: 32,
            ..ResourceLimits::DEFAULT
        },
        ..ImportOptions::default()
    };
    let mut many_pars = String::from(r"{\rtf1\ansi ");
    for _ in 0..40 {
        many_pars.push_str(r"\par");
    }
    many_pars.push('}');
    let par_err = import_rtf_to_package(many_pars.as_bytes(), &tight)
        .expect_err("pathological \\par stream must trip upfront node limit");
    assert!(
        matches!(par_err, IoError::LimitExceeded(ref m) if m.contains("RTF node count")),
        "expected upfront RtfParser node limit, got {par_err:?}"
    );

    let mut many_tabs = String::from(r"{\rtf1\ansi ");
    for _ in 0..40 {
        many_tabs.push_str(r"\tab");
    }
    many_tabs.push('}');
    let tab_err = import_rtf_to_package(many_tabs.as_bytes(), &tight)
        .expect_err("pathological \\tab stream must trip upfront node limit");
    assert!(
        matches!(tab_err, IoError::LimitExceeded(ref m) if m.contains("RTF node count")),
        "expected upfront RtfParser node limit, got {tab_err:?}"
    );
}

#[test]
fn rtf_export_preserves_footnote_hyperlinks_and_images() {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/></Relationships>"#
    );
    let fn_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rFnLink" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org/footnote" TargetMode="External"/><Relationship Id="rFnImg" Type="{REL_TYPE_IMAGE}" Target="media/fn_icon.png"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:t>Body text</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let fn_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote><w:footnote w:id="1"><w:p><w:hyperlink r:id="rFnLink"><w:r><w:t>Footnote Link</w:t></w:r></w:hyperlink><w:r><w:drawing xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><wp:inline><wp:extent cx="9525" cy="9525"/><wp:docPr id="1" name="FnPic"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="FnPic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rFnImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="9525" cy="9525"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
    );
    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"/>"#
    );
    let entries: Vec<(String, &[u8])> = vec![
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        (
            "word/_rels/footnotes.xml.rels".to_owned(),
            fn_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/footnotes.xml".to_owned(), fn_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/media/fn_icon.png".to_owned(), TINY_PNG_BYTES),
    ];
    let zip = write_zip_deterministic(&entries).expect("write footnote media zip");
    let (pkg, _) =
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("parse footnote media pkg");

    let artifact = export_document_to_rtf(&export_ctx(&pkg), &ExportOptions::default())
        .expect("export rtf with footnote link and image");
    let rtf_str = std::str::from_utf8(&artifact.bytes).expect("utf-8 rtf");
    assert!(
        rtf_str.contains(r#"HYPERLINK "https://example.org/footnote""#),
        "expected footnote hyperlink in exported RTF: {rtf_str}"
    );
    assert!(
        rtf_str.contains(r"\pngblip"),
        "expected footnote image in exported RTF: {rtf_str}"
    );
}

#[test]
fn rtf_clamped_picture_preserves_twip_aligned_extents_across_round_trip() {
    let hex = png_hex();
    let rtf = format!(r"{{\rtf1\ansi\pard{{\pict\pngblip\picwgoal10635\pichgoal1050 {hex}}}\par}}");
    let first = import_rtf_to_package(rtf.as_bytes(), &ImportOptions::default())
        .expect("import oversized pict");
    let exported = export_document_to_rtf(&export_ctx(&first.package), &ExportOptions::default())
        .expect("export oversized pict");
    let reloaded = import_rtf_to_package(&exported.bytes, &ImportOptions::default())
        .expect("reload oversized pict");

    let d1 = rocx_store::semantic_digest(&first.package);
    let d2 = rocx_store::semantic_digest(&reloaded.package);
    let diffs = rocx_store::diff_semantic_digests(&d1, &d2);
    assert!(
        diffs.is_empty(),
        "expected identical extents, got {diffs:?}"
    );
}

#[test]
fn rtf_tabs_and_literal_tab_bytes_preserve_run_properties() {
    let rtf = b"{\\rtf1\\ansi{\\fonttbl{\\f0 Arial;}}\\pard\\f0\\fs20\t\\b\\fs24 Bold\\tab\\b0\\fs20 Tail\\par}";
    let first = import_rtf_to_package(rtf, &ImportOptions::default()).expect("import tabs");
    let exported = export_document_to_rtf(&export_ctx(&first.package), &ExportOptions::default())
        .expect("export tabs");
    let reloaded =
        import_rtf_to_package(&exported.bytes, &ImportOptions::default()).expect("reload tabs");

    let d1 = rocx_store::semantic_digest(&first.package);
    let d2 = rocx_store::semantic_digest(&reloaded.package);
    let diffs = rocx_store::diff_semantic_digests(&d1, &d2);
    assert!(
        diffs.is_empty(),
        "expected identical tab run props, got {diffs:?}"
    );

    let doc_story = d1
        .stories
        .iter()
        .find(|s| s.part_name == "word/document.xml")
        .expect("document story");
    assert!(
        doc_story.paragraphs[0].run_properties.len() == 4
            && doc_story.paragraphs[0].run_properties[0]
                .iter()
                .any(|p| p == "sz(val=20)")
            && doc_story.paragraphs[0].run_properties[2]
                .iter()
                .any(|p| p == "b"),
        "expected preserved run properties on tab runs: {:?}",
        doc_story.paragraphs[0].run_properties
    );
}

#[test]
fn rtf_table_vertical_merge_trailing_trowd_and_empty_cell_para_round_trip() {
    let rtf = concat!(
        r"{\rtf1\ansi",
        r"\trowd\clvmgf\cellx2400\cellx4800\pard\intbl Top\par\par\cell\pard\intbl Right\cell\row",
        r"\pard\intbl Bottom\cell\pard\intbl Next{\footnote\pard\plain Note}\cell\trowd\clvmrg\cellx2400\cellx4800\row",
        r"\pard After\par}",
    );
    let first =
        import_rtf_to_package(rtf.as_bytes(), &ImportOptions::default()).expect("import table");
    let exported = export_document_to_rtf(&export_ctx(&first.package), &ExportOptions::default())
        .expect("export table");
    let rtf_str = std::str::from_utf8(&exported.bytes).expect("utf-8 rtf");
    assert!(rtf_str.contains(r"\clvmgf"), "missing \\clvmgf: {rtf_str}");
    assert!(rtf_str.contains(r"\clvmrg"), "missing \\clvmrg: {rtf_str}");

    let reloaded =
        import_rtf_to_package(&exported.bytes, &ImportOptions::default()).expect("reload table");
    let d1 = rocx_store::semantic_digest(&first.package);
    let d2 = rocx_store::semantic_digest(&reloaded.package);
    let diffs = rocx_store::diff_semantic_digests(&d1, &d2);
    assert!(
        diffs.is_empty(),
        "expected table round-trip match, got {diffs:?}"
    );
    assert_eq!(
        collect_para_texts(&reloaded.package),
        vec!["Top", "", "Right", "Bottom", "Next\u{FFFC}", "After"]
    );
}

#[test]
fn rtf_non_table_paragraph_flushes_unclosed_cell_in_stream_order() {
    let rtf = concat!(
        r"{\rtf1\ansi",
        r"\trowd\cellx2400\cellx4800\pard\intbl 1\cell\pard\intbl First{\footnote\pard\plain FnOne}\par",
        r"\pard Body{\footnote\pard\plain FnTwo}\par",
        r"\pard\intbl Second\cell\trowd\cellx2400\cellx4800\row}",
    );
    let first = import_rtf_to_package(rtf.as_bytes(), &ImportOptions::default())
        .expect("import unclosed cell");
    let exported = export_document_to_rtf(&export_ctx(&first.package), &ExportOptions::default())
        .expect("export unclosed cell");
    let reloaded = import_rtf_to_package(&exported.bytes, &ImportOptions::default())
        .expect("reload unclosed cell");

    let d1 = rocx_store::semantic_digest(&first.package);
    let d2 = rocx_store::semantic_digest(&reloaded.package);
    let diffs = rocx_store::diff_semantic_digests(&d1, &d2);
    assert!(
        diffs.is_empty(),
        "expected footnote order preserved, got {diffs:?}"
    );
    assert_eq!(
        collect_para_texts(&reloaded.package),
        vec!["1", "First\u{FFFC}", "Body\u{FFFC}", "Second", ""]
    );
}

#[test]
fn rtf_drawing_extent_handles_i64_max_without_overflow() {
    use rocx_contracts::{PartId, ResourceLimits};
    use rocx_store::{WML_NS, WP_NS, WarningCollector, build_ooxml_part, read_xml_bounded};

    let xml = format!(
        r#"<w:drawing xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}"><wp:extent cx="{}" cy="{}"/></w:drawing>"#,
        i64::MAX,
        i64::MAX
    );
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("parse xml");
    let mut warnings = WarningCollector::new(8);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").expect("part id"),
        "application/xml",
        &raw,
        &mut warnings,
    )
    .expect("build part");
    let (w, h) = super::find_drawing_extent_twips(&part.root, &[]);
    assert!(w > 0 && h > 0);
}

#[test]
fn rtf_export_hanging_indent_i32_min_does_not_panic() {
    use rocx_contracts::{PartId, ResourceLimits};
    use rocx_store::{WML_NS, WarningCollector, build_ooxml_part, read_xml_bounded};

    let xml = format!(
        r#"<w:pPr xmlns:w="{WML_NS}"><w:ind w:hanging="{}"/></w:pPr>"#,
        i32::MIN
    );
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("parse pPr");
    let mut warnings = WarningCollector::new(8);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").expect("part id"),
        "application/xml",
        &raw,
        &mut warnings,
    )
    .expect("build part");
    let mut out = String::new();
    super::rtf_operations::emit_rtf_ppr_direct(&part.root, &mut out);
    assert!(out.contains("\\fi-2147483648"), "output={out}");
}
