use rocx_contracts::{PartId, PrivacyScrubOptions, ResourceLimits};

use crate::namespaces::{
    APP_PROPS_NS, CP_NS, DC_NS, DCTERMS_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, RELS_NS, WML_NS,
    XSI_NS,
};
use crate::opc::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_CORE_PROPERTIES, CONTENT_TYPE_DOCUMENT_MAIN,
    CONTENT_TYPE_EXTENDED_PROPERTIES, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, REL_TYPE_COMMENTS, REL_TYPE_CORE_PROPERTIES, REL_TYPE_EXTENDED_PROPERTIES,
    REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, read_zip_bounded,
    write_zip_deterministic,
};
use crate::ops::privacy::{
    PNG_SIGNATURE, apply_scrub_privacy_metadata, audit_privacy_metadata, scrub_image_metadata_bytes,
};
use crate::package::OoxmlPackage;
use crate::revision_view::project_final_paragraph_text;
use crate::store::{TransactionOptions, TreePackageStore};

fn test_crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn push_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
    let len = u32::try_from(payload.len()).expect("png payload fits u32");
    out.extend_from_slice(&len.to_be_bytes());
    let start = out.len();
    out.extend_from_slice(tag);
    out.extend_from_slice(payload);
    let crc = test_crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn build_png_with_metadata() -> Vec<u8> {
    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let ihdr = [
        0, 0, 0, 1, // width = 1
        0, 0, 0, 1, // height = 1
        8, // bit depth
        2, // RGB
        0, 0, 0,
    ];
    push_png_chunk(&mut png, b"IHDR", &ihdr);
    push_png_chunk(&mut png, b"sRGB", &[0]);
    push_png_chunk(&mut png, b"tEXt", b"Owner\0CameraOwner");
    push_png_chunk(&mut png, b"eXIf", b"II*\0CameraOwner");
    push_png_chunk(&mut png, b"tIME", &[0x07, 0xEA, 11, 27, 14, 0, 0]);
    push_png_chunk(
        &mut png,
        b"IDAT",
        &[0x78, 0x9C, 0x63, 0x60, 0x00, 0x00, 0x00, 0x04, 0x00, 0x01],
    );
    push_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn push_jpeg_segment(out: &mut Vec<u8>, marker: u8, payload: &[u8]) {
    out.push(0xFF);
    out.push(marker);
    let total_len = u16::try_from(payload.len() + 2).expect("jpeg segment fits u16");
    out.extend_from_slice(&total_len.to_be_bytes());
    out.extend_from_slice(payload);
}

fn build_jpeg_with_exif() -> Vec<u8> {
    let mut jpg = vec![0xFF, 0xD8];
    push_jpeg_segment(
        &mut jpg,
        0xE0,
        b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x00\x00",
    );
    push_jpeg_segment(&mut jpg, 0xE1, b"Exif\0\0CameraOwner");
    push_jpeg_segment(&mut jpg, 0xED, b"Photoshop 3.0\0CameraOwner");
    push_jpeg_segment(&mut jpg, 0xFE, b"CameraOwner comment");
    push_jpeg_segment(&mut jpg, 0xC0, &[8, 0, 1, 0, 1, 1, 1, 0x11, 0]);
    push_jpeg_segment(&mut jpg, 0xDA, &[1, 1, 0, 0, 63, 0]);
    jpg.extend_from_slice(&[0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD9]);
    jpg
}

fn build_dirty_package() -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Default Extension="jpg" ContentType="image/jpeg"/>
                <Default Extension="png" ContentType="image/png"/>
                <Default Extension="bin" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.printerSettings"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
                <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
                <Override PartName="/docProps/core.xml" ContentType="{CONTENT_TYPE_CORE_PROPERTIES}"/>
                <Override PartName="/docProps/app.xml" ContentType="{CONTENT_TYPE_EXTENDED_PROPERTIES}"/>
                <Override PartName="/docProps/custom.xml" ContentType="application/vnd.openxmlformats-officedocument.custom-properties+xml"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_CORE_PROPERTIES}" Target="docProps/core.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_EXTENDED_PROPERTIES}" Target="docProps/app.xml"/>
                <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties" Target="docProps/custom.xml"/>
            </Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
                <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/printerSettings" Target="printerSettings/printerSettings1.bin"/>
                <Relationship Id="rId5" Type="{REL_TYPE_IMAGE}" Target="media/photo.jpg"/>
                <Relationship Id="rId6" Type="{REL_TYPE_IMAGE}" Target="media/diagram.png"/>
            </Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
                <w:body>
                    <w:p w:rsidR="00AA11BB" w:rsidRDefault="00AA11BB">
                        <w:commentRangeStart w:id="1"/>
                        <w:ins w:id="10" w:author="Alice Secret" w:date="2026-11-27T10:00:00Z">
                            <w:r w:rsidR="00AA11BB"><w:t>Kept text</w:t></w:r>
                        </w:ins>
                        <w:del w:id="11" w:author="Alice Secret" w:date="2026-11-27T10:01:00Z">
                            <w:r><w:delText>Removed secret</w:delText></w:r>
                        </w:del>
                        <w:commentRangeEnd w:id="1"/>
                        <w:r><w:commentReference w:id="1"/></w:r>
                    </w:p>
                    <w:sectPr w:rsidSect="00AA11BB">
                        <w:pgSz w:w="12240" w:h="15840"/>
                        <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                        <w:printerSettings r:id="rId4"/>
                    </w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}">
                <w:trackRevisions/>
                <w:saveThroughXslt w:xslt="https://example.invalid/Alice Secret.xsl"/>
                <w:rsids><w:rsidRoot w:val="00AA11BB"/><w:rsid w:val="00AA11BB"/></w:rsids>
            </w:settings>"#
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}">
                <w:comment w:id="1" w:author="Alice Secret" w:initials="AS" w:date="2026-11-27T10:02:00Z">
                    <w:p><w:r><w:t>Private note</w:t></w:r></w:p>
                </w:comment>
            </w:comments>"#
    );
    let core = format!(
        r#"<cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}" xmlns:dcterms="{DCTERMS_NS}" xmlns:xsi="{XSI_NS}">
                <dc:title>Confidential Title</dc:title>
                <dc:subject>Secret Subject</dc:subject>
                <dc:creator>Alice Secret</dc:creator>
                <cp:keywords>top-secret</cp:keywords>
                <dc:description>Private Description</dc:description>
                <cp:category>Restricted</cp:category>
                <cp:lastModifiedBy>Bob Reviewer</cp:lastModifiedBy>
                <dcterms:created xsi:type="dcterms:W3CDTF">2026-11-27T08:00:00Z</dcterms:created>
                <dcterms:modified xsi:type="dcterms:W3CDTF">2026-11-27T09:00:00Z</dcterms:modified>
            </cp:coreProperties>"#
    );
    let app = format!(
        r#"<Properties xmlns="{APP_PROPS_NS}">
                <Application>SecretApp</Application>
                <Company>SecretCorp</Company>
                <Manager>Alice Secret</Manager>
                <TotalTime>42</TotalTime>
                <Pages>1</Pages>
            </Properties>"#
    );
    let custom = r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">
                <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="ClientCode">
                    <vt:lpwstr>ClientCode</vt:lpwstr>
                </property>
            </Properties>"#;
    let jpg = build_jpeg_with_exif();
    let png = build_png_with_metadata();
    let printer_bin = b"RAW_PRINTER_DEVMODE_Alice Secret".to_vec();

    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/comments.xml".to_owned(), comments.as_bytes()),
        ("docProps/core.xml".to_owned(), core.as_bytes()),
        ("docProps/app.xml".to_owned(), app.as_bytes()),
        ("docProps/custom.xml".to_owned(), custom.as_bytes()),
        ("word/media/photo.jpg".to_owned(), &jpg),
        ("word/media/diagram.png".to_owned(), &png),
        (
            "word/printerSettings/printerSettings1.bin".to_owned(),
            &printer_bin,
        ),
    ])
    .expect("build dirty zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open dirty pkg")
        .0
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn assert_forbidden_bytes_absent(serialized: &[u8]) {
    let unzipped =
        read_zip_bounded(serialized, &ResourceLimits::DEFAULT).expect("unzip clean docx");
    for forbidden in [
        b"Alice Secret".as_slice(),
        b"Bob Reviewer".as_slice(),
        b"SecretCorp".as_slice(),
        b"SecretApp".as_slice(),
        b"ClientCode".as_slice(),
        b"Private note".as_slice(),
        b"Removed secret".as_slice(),
        b"00AA11BB".as_slice(),
        b"CameraOwner".as_slice(),
        b"printerSettings".as_slice(),
    ] {
        assert!(
            !contains_bytes(serialized, forbidden),
            "raw serialized docx still contains {:?}",
            String::from_utf8_lossy(forbidden)
        );
        for entry in &unzipped.entries {
            assert!(
                !contains_bytes(&entry.bytes, forbidden),
                "entry `{}` still contains {:?}",
                entry.part_id,
                String::from_utf8_lossy(forbidden)
            );
        }
    }
}

fn assert_before_audit(pkg: &OoxmlPackage) {
    let before_audit = audit_privacy_metadata(pkg);
    assert!(before_audit.has_findings());
    assert!(before_audit.has_core_metadata);
    assert_eq!(before_audit.author.as_deref(), Some("Alice Secret"));
    assert_eq!(before_audit.last_saved_by.as_deref(), Some("Bob Reviewer"));
    assert_eq!(before_audit.company.as_deref(), Some("SecretCorp"));
    assert_eq!(before_audit.custom_property_count, 1);
    assert_eq!(before_audit.comment_count, 1);
    assert!(before_audit.revision_count >= 2);
    assert!(before_audit.rsid_count >= 4);
    assert!(before_audit.has_printer_settings);
    assert_eq!(before_audit.images_with_metadata, 2);
}

fn assert_scrub_report_and_clean_state(
    store: &TreePackageStore,
    report: rocx_contracts::PrivacyScrubReport,
) {
    assert!(report.cleared_core_fields >= 9);
    assert!(report.cleared_app_fields >= 4);
    assert_eq!(report.removed_custom_properties, 1);
    assert_eq!(report.removed_comments, 1);
    assert!(report.resolved_revisions >= 2);
    assert!(report.stripped_rsids >= 4);
    assert!(report.removed_printer_settings >= 1);
    assert_eq!(report.scrubbed_images, 2);

    let after_audit = audit_privacy_metadata(store.package());
    assert!(
        !after_audit.has_findings(),
        "expected clean audit, got {after_audit:?}"
    );
    store
        .package()
        .validate_invariants()
        .expect("scrubbed package invariants valid");

    let body = &store.package().main_part().root.children[0]
        .as_element()
        .expect("body");
    let para = body.children[0].as_element().expect("para");
    assert_eq!(project_final_paragraph_text(para), "Kept text");

    let cleaned_jpg = store
        .package()
        .raw_part(&PartId::new("word/media/photo.jpg").unwrap())
        .expect("cleaned jpg present");
    assert_eq!(scrub_image_metadata_bytes(cleaned_jpg), None);
    assert!(cleaned_jpg.starts_with(b"\xFF\xD8"));
    assert!(cleaned_jpg.ends_with(b"\xFF\xD9"));

    let cleaned_png = store
        .package()
        .raw_part(&PartId::new("word/media/diagram.png").unwrap())
        .expect("cleaned png present");
    assert_eq!(scrub_image_metadata_bytes(cleaned_png), None);
    assert!(cleaned_png.starts_with(PNG_SIGNATURE));

    let serialized = store.package().to_bytes().expect("serialize clean docx");
    assert_forbidden_bytes_absent(&serialized);
}

fn assert_undo_redo_privacy(store: &mut TreePackageStore) {
    assert!(store.undo().is_some());
    let undone_audit = audit_privacy_metadata(store.package());
    assert!(undone_audit.has_findings());
    assert_eq!(undone_audit.author.as_deref(), Some("Alice Secret"));
    assert_eq!(undone_audit.company.as_deref(), Some("SecretCorp"));
    assert_eq!(undone_audit.comment_count, 1);
    assert_eq!(undone_audit.images_with_metadata, 2);

    assert!(store.redo().is_some());
    assert!(!audit_privacy_metadata(store.package()).has_findings());
}

#[test]
fn privacy_audit_and_scrub_strip_all_identifying_bytes_and_undo_cleanly() {
    let pkg = build_dirty_package();
    assert_before_audit(&pkg);

    let mut store = TreePackageStore::new(pkg);
    let report = crate::scrub_privacy_metadata(
        &mut store,
        &PrivacyScrubOptions::all(),
        TransactionOptions::interactive(),
    )
    .expect("scrub privacy metadata succeeds");

    assert_scrub_report_and_clean_state(&store, report);
    assert_undo_redo_privacy(&mut store);
}

#[test]
fn selective_privacy_scrub_and_lifecycle_op_and_protection_guards() {
    use crate::errors::StoreRejection;
    use crate::ops::LifecycleOp;
    use crate::revision_view::DocumentProtectionEdit;

    let pkg = build_dirty_package();
    let mut store = TreePackageStore::new(pkg);

    // Selective scrub: only clear core properties, leave comments/images untouched.
    let core_only = PrivacyScrubOptions {
        strip_core_properties: true,
        ..Default::default()
    };
    let partial =
        crate::scrub_privacy_metadata(&mut store, &core_only, TransactionOptions::interactive())
            .expect("core-only scrub succeeds");
    assert!(partial.cleared_core_fields >= 9);
    assert_eq!(partial.removed_comments, 0);
    assert_eq!(partial.scrubbed_images, 0);
    let audit_mid = audit_privacy_metadata(store.package());
    assert!(!audit_mid.has_core_metadata);
    assert_eq!(audit_mid.comment_count, 1);
    assert_eq!(audit_mid.images_with_metadata, 2);

    // LifecycleOp::ScrubPrivacyMetadata directly on TreePackageStore works cleanly.
    store
        .apply_lifecycle_op(
            &LifecycleOp::ScrubPrivacyMetadata(PrivacyScrubOptions::all()),
            TransactionOptions::interactive(),
        )
        .expect("direct LifecycleOp::ScrubPrivacyMetadata succeeds");
    assert!(!audit_privacy_metadata(store.package()).has_findings());

    // ReadOnly document protection rejects privacy scrub cleanly.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::ReadOnly,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .expect("enable readOnly protection");
    let err = crate::scrub_privacy_metadata(
        &mut store,
        &PrivacyScrubOptions::all(),
        TransactionOptions::interactive(),
    )
    .expect_err("readOnly protection must reject scrub");
    assert_eq!(err, StoreRejection::DocumentProtected);
}

#[test]
fn jpeg_fill_bytes_restart_markers_and_png_ztxt_itxt_scrubbing() {
    // JPEG with fill 0xFF bytes, APP1 EXIF, APP2 ICC after EXIF, APP12/13/14, and RST0 in scan.
    let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xFF];
    jpg.push(0xE0);
    jpg.extend_from_slice(&16u16.to_be_bytes());
    jpg.extend_from_slice(b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x00\x00");
    push_jpeg_segment(&mut jpg, 0xE1, b"Exif\0\0Owner");
    push_jpeg_segment(&mut jpg, 0xE2, b"ICC_PROFILE\0\x01\x01");
    push_jpeg_segment(&mut jpg, 0xEC, b"Ducky");
    push_jpeg_segment(&mut jpg, 0xED, b"Photoshop");
    push_jpeg_segment(&mut jpg, 0xEE, b"Adobe");
    push_jpeg_segment(&mut jpg, 0xDA, &[1, 1, 0, 0, 63, 0]);
    jpg.extend_from_slice(&[0x12, 0xFF, 0xD0, 0xFF, 0x00, 0x34, 0xFF, 0xD9]);

    let cleaned_jpg = scrub_image_metadata_bytes(&jpg).expect("jpeg metadata stripped");
    assert_eq!(scrub_image_metadata_bytes(&cleaned_jpg), None);
    assert!(cleaned_jpg.starts_with(b"\xFF\xD8"));
    assert!(cleaned_jpg.ends_with(b"\xFF\xD9"));
    assert!(!contains_bytes(&cleaned_jpg, b"Owner"));
    assert!(!contains_bytes(&cleaned_jpg, b"Ducky"));
    assert!(!contains_bytes(&cleaned_jpg, b"Photoshop"));

    // PNG with zTXt and iTXt alongside PLTE/tRNS/gAMA/IDAT/IEND.
    let mut png = Vec::new();
    png.extend_from_slice(PNG_SIGNATURE);
    push_png_chunk(&mut png, b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 3, 0, 0, 0]);
    push_png_chunk(&mut png, b"PLTE", &[0x11, 0x22, 0x33]);
    push_png_chunk(&mut png, b"tRNS", &[0xFF]);
    push_png_chunk(&mut png, b"gAMA", &[0, 0, 0xB1, 0x8F]);
    push_png_chunk(&mut png, b"zTXt", b"Author\0\0compressed");
    push_png_chunk(&mut png, b"iTXt", b"Comment\0\0\0\0\0SecretUTF8");
    push_png_chunk(
        &mut png,
        b"IDAT",
        &[0x78, 0x9C, 0x63, 0x60, 0x00, 0x00, 0x00, 0x04, 0x00, 0x01],
    );
    push_png_chunk(&mut png, b"IEND", &[]);

    let cleaned_png = scrub_image_metadata_bytes(&png).expect("png zTXt/iTXt stripped");
    assert_eq!(scrub_image_metadata_bytes(&cleaned_png), None);
    assert!(!contains_bytes(&cleaned_png, b"SecretUTF8"));
    assert!(contains_bytes(&cleaned_png, b"PLTE"));
    assert!(contains_bytes(&cleaned_png, b"tRNS"));
    assert!(contains_bytes(&cleaned_png, b"gAMA"));
}

#[test]
fn image_scrubber_handles_malformed_and_clean_inputs_safely() {
    assert_eq!(scrub_image_metadata_bytes(b""), None);
    assert_eq!(scrub_image_metadata_bytes(b"not an image"), None);
    assert_eq!(scrub_image_metadata_bytes(b"\xFF\xD8"), None);
    assert_eq!(
        scrub_image_metadata_bytes(b"\xFF\xD8\xFF\xE1\x00\x01"),
        None
    );
    assert_eq!(
        scrub_image_metadata_bytes(b"\xFF\xD8\xFF\xE1\x00\x20"),
        None
    );
    assert_eq!(
        scrub_image_metadata_bytes(b"\x89PNG\r\n\x1a\n\x00\x00"),
        None
    );

    // Corrupt CRC on PNG must return None safely.
    let mut bad_crc_png = build_png_with_metadata();
    let last = bad_crc_png.len() - 1;
    bad_crc_png[last] ^= 0xFF;
    assert_eq!(scrub_image_metadata_bytes(&bad_crc_png), None);

    // Clean JPEG with JFIF + ICC_PROFILE (no EXIF) must return None.
    let mut clean_jpg = vec![0xFF, 0xD8];
    push_jpeg_segment(
        &mut clean_jpg,
        0xE0,
        b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x00\x00",
    );
    push_jpeg_segment(&mut clean_jpg, 0xE2, b"ICC_PROFILE\0\x01\x01");
    push_jpeg_segment(&mut clean_jpg, 0xDA, &[1, 1, 0, 0, 63, 0]);
    clean_jpg.extend_from_slice(&[0x12, 0xFF, 0xD9]);
    assert_eq!(scrub_image_metadata_bytes(&clean_jpg), None);

    // Clean package scrub is idempotent with zero changes.
    let mut clean_pkg = OoxmlPackage::new_blank();
    assert!(!audit_privacy_metadata(&clean_pkg).has_findings());
    let report = apply_scrub_privacy_metadata(&mut clean_pkg, &PrivacyScrubOptions::all())
        .expect("clean scrub succeeds");
    assert_eq!(report.cleared_core_fields, 0);
    assert_eq!(report.scrubbed_images, 0);
}

fn build_pkg_from_entries(entries: &[(String, &[u8])]) -> OoxmlPackage {
    let bytes = write_zip_deterministic(entries).expect("build test zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open test pkg")
        .0
}

fn assert_clean_zip_lacks(pkg: &OoxmlPackage, needles: &[&[u8]]) {
    let serialized = pkg.to_bytes().expect("serialize pkg");
    let unzipped = read_zip_bounded(&serialized, &ResourceLimits::DEFAULT).expect("unzip");
    for needle in needles {
        assert!(
            !contains_bytes(&serialized, needle),
            "zip bytes still contain {:?}",
            String::from_utf8_lossy(needle)
        );
        for entry in &unzipped.entries {
            assert!(
                !contains_bytes(&entry.bytes, needle),
                "entry `{}` still contains {:?}",
                entry.part_id,
                String::from_utf8_lossy(needle)
            );
        }
    }
}

#[test]
fn mid_body_sect_pr_change_and_pr_changes_scrub_cleanly() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr>
                        <w:pPrChange w:id="49" w:author="Alice Secret" w:date="2026-11-27T10:00:00Z"><w:pPr/></w:pPrChange>
                        <w:sectPr>
                            <w:pgSz w:w="12240" w:h="15840"/>
                            <w:sectPrChange w:id="50" w:author="Alice Secret" w:date="2026-11-27T10:01:00Z">
                                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr>
                            </w:sectPrChange>
                        </w:sectPr>
                    </w:pPr>
                    <w:r><w:rPr><w:rPrChange w:id="51" w:author="Alice Secret"><w:rPr/></w:rPrChange></w:rPr><w:t>Sec1</w:t></w:r>
                </w:p>
                <w:tbl>
                    <w:tblPr><w:tblPrChange w:id="52" w:author="Alice Secret"><w:tblPr/></w:tblPrChange></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="2400"/><w:tblGridChange w:id="53" w:author="Alice Secret"><w:tblGrid><w:gridCol w:w="1200"/></w:tblGrid></w:tblGridChange></w:tblGrid>
                    <w:tr>
                        <w:tblPrEx><w:tblPrExChange w:id="54" w:author="Alice Secret"><w:tblPrEx/></w:tblPrExChange></w:tblPrEx>
                        <w:trPr><w:trPrChange w:id="55" w:author="Alice Secret"><w:trPr/></w:trPrChange></w:trPr>
                        <w:tc>
                            <w:tcPr><w:tcPrChange w:id="56" w:author="Alice Secret"><w:tcPr/></w:tcPrChange></w:tcPr>
                            <w:p><w:r><w:t>Cell</w:t></w:r></w:p>
                        </w:tc>
                    </w:tr>
                </w:tbl>
                <w:sectPr>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:sectPrChange w:id="57" w:author="Alice Secret">
                        <w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr>
                    </w:sectPrChange>
                </w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_from_entries(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ]);

    let before = audit_privacy_metadata(&pkg);
    assert!(before.revision_count >= 9);

    let mut store = TreePackageStore::new(pkg);
    let report = crate::scrub_privacy_metadata(
        &mut store,
        &PrivacyScrubOptions::all(),
        TransactionOptions::interactive(),
    )
    .expect("scrub handles mid-body sectPrChange and *PrChange");
    assert!(report.resolved_revisions >= 9);
    assert!(!audit_privacy_metadata(store.package()).has_findings());
    assert_clean_zip_lacks(
        store.package(),
        &[
            b"Alice Secret",
            b"sectPrChange",
            b"pPrChange",
            b"rPrChange",
            b"tblPrChange",
            b"tblGridChange",
            b"tblPrExChange",
            b"trPrChange",
            b"tcPrChange",
        ],
    );
}

#[test]
fn case_mismatched_non_media_image_scrubs_without_duplicate_part_name() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="jpg" ContentType="image/jpeg"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_IMAGE}" Target="../customImages/photo.jpg"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Img</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let jpg = build_jpeg_with_exif();

    let pkg = build_pkg_from_entries(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("customImages/Photo.JPG".to_owned(), &jpg),
    ]);

    assert_eq!(audit_privacy_metadata(&pkg).images_with_metadata, 1);
    let mut store = TreePackageStore::new(pkg);
    let report = crate::scrub_privacy_metadata(
        &mut store,
        &PrivacyScrubOptions::all(),
        TransactionOptions::interactive(),
    )
    .expect("case-mismatched image scrubs without DuplicatePartName");
    assert_eq!(report.scrubbed_images, 1);
    assert!(!audit_privacy_metadata(store.package()).has_findings());
    assert!(
        store
            .package()
            .raw_parts()
            .contains_key(&PartId::new("customImages/Photo.JPG").unwrap())
    );
    assert_eq!(store.package().raw_parts().len(), 1);
    assert_clean_zip_lacks(store.package(), &[b"CameraOwner"]);
}

#[test]
fn printer_settings_default_removed_even_when_bin_shared_with_override_ole() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="bin" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.printerSettings"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/embeddings/oleObject1.bin" ContentType="application/vnd.openxmlformats-officedocument.oleObject"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/printerSettings" Target="printerSettings/printerSettings1.bin"/><Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject" Target="embeddings/oleObject1.bin"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:t>Doc</w:t></w:r></w:p><w:sectPr><w:printerSettings r:id="rId3"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);

    let pkg = build_pkg_from_entries(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        (
            "word/printerSettings/printerSettings1.bin".to_owned(),
            b"DEVMODE_DATA",
        ),
        (
            "word/embeddings/oleObject1.bin".to_owned(),
            b"OLE_EMBED_PAYLOAD",
        ),
    ]);

    let mut store = TreePackageStore::new(pkg);
    let report = crate::scrub_privacy_metadata(
        &mut store,
        &PrivacyScrubOptions::all(),
        TransactionOptions::interactive(),
    )
    .expect("scrub removes printerSettings default despite shared .bin override");
    assert!(report.removed_printer_settings >= 1);
    assert!(!audit_privacy_metadata(store.package()).has_findings());
    assert!(
        store
            .package()
            .raw_part(&PartId::new("word/embeddings/oleObject1.bin").unwrap())
            .is_some()
    );
    assert_clean_zip_lacks(store.package(), &[b"printerSettings", b"DEVMODE_DATA"]);
}

#[test]
fn trailing_and_pre_sect_pr_deleted_paragraph_mark_scrubs_cleanly() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:rPr><w:del w:id="73" w:author="Carol Secret"/></w:rPr></w:pPr><w:r><w:t>BeforeTable</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc>
                    <w:p><w:pPr><w:rPr><w:del w:id="72" w:author="Bob Secret"/></w:rPr></w:pPr><w:r><w:t>CellEnd</w:t></w:r></w:p>
                </w:tc></w:tr></w:tbl>
                <w:p><w:pPr><w:rPr><w:del w:id="71" w:author="Alice Secret"/></w:rPr></w:pPr><w:r><w:t>BeforeSect</w:t></w:r></w:p>
                <w:sectPr/>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);

    let pkg = build_pkg_from_entries(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ]);

    let mut store = TreePackageStore::new(pkg);
    let report = crate::scrub_privacy_metadata(
        &mut store,
        &PrivacyScrubOptions::all(),
        TransactionOptions::interactive(),
    )
    .expect("unmergeable trailing/pre-sectPr deleted paragraph mark scrubs cleanly");
    assert!(report.resolved_revisions >= 3);
    assert!(!audit_privacy_metadata(store.package()).has_findings());
    assert_clean_zip_lacks(
        store.package(),
        &[b"Alice Secret", b"Bob Secret", b"Carol Secret"],
    );
    let body = store.package().main_part().root.children[0]
        .as_element()
        .expect("body");
    assert_eq!(
        project_final_paragraph_text(body.children[0].as_element().unwrap()),
        "BeforeTable"
    );
    assert_eq!(
        project_final_paragraph_text(body.children[2].as_element().unwrap()),
        "BeforeSect"
    );
}

fn build_modern_people_and_comments_pii_pkg() -> OoxmlPackage {
    use crate::namespaces::{RELS_NS, W14_NS, W15_NS, W16CEX_NS, W16CID_NS, W16SE_NS};
    use crate::opc::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_COMMENTS_EXTENSIBLE,
        CONTENT_TYPE_COMMENTS_IDS, CONTENT_TYPE_PEOPLE, REL_TYPE_COMMENTS,
        REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_COMMENTS_IDS,
        REL_TYPE_HYPERLINK, REL_TYPE_PEOPLE,
    };

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
                <Override PartName="/word/commentsExtended.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENDED}"/>
                <Override PartName="/word/commentsIds.xml" ContentType="{CONTENT_TYPE_COMMENTS_IDS}"/>
                <Override PartName="/word/commentsExtensible.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENSIBLE}"/>
                <Override PartName="/word/people.xml" ContentType="{CONTENT_TYPE_PEOPLE}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_COMMENTS_EXTENDED}" Target="commentsExtended.xml"/>
                <Relationship Id="rId4" Type="{REL_TYPE_COMMENTS_IDS}" Target="commentsIds.xml"/>
                <Relationship Id="rId5" Type="{REL_TYPE_COMMENTS_EXTENSIBLE}" Target="commentsExtensible.xml"/>
                <Relationship Id="rId6" Type="{REL_TYPE_PEOPLE}" Target="people.xml"/>
            </Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:commentRangeStart w:id="1"/><w:r><w:t>Body</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r></w:p></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:w16se="{W16SE_NS}" xmlns:r="{RELS_NS}">
                <w:comment w:id="1" w:author="SecretAuthor" w:initials="SA" w:date="2026-12-01T10:00:00Z">
                    <w:p w14:paraId="11223344">
                        <w:hyperlink r:id="rIdMailto"><w:r><w:t>email</w:t></w:r></w:hyperlink>
                        <w16se:mention w16se:userId="secret@corp.example" w16se:handle="mailto:secret@corp.example"><w:r><w:t>@SecretMention</w:t></w:r></w16se:mention>
                    </w:p>
                </w:comment>
            </w:comments>"#
    );
    let comments_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdMailto" Type="{REL_TYPE_HYPERLINK}" Target="mailto:secret@corp.example" TargetMode="External"/></Relationships>"#
    );
    let comments_ext = format!(
        r#"<w15:commentsEx xmlns:w15="{W15_NS}"><w15:commentEx w15:paraId="11223344" w15:done="0"/></w15:commentsEx>"#
    );
    let comments_ids = format!(
        r#"<w16cid:commentsIds xmlns:w16cid="{W16CID_NS}"><w16cid:commentId w16cid:paraId="11223344" w16cid:durableId="99AABBCC"/></w16cid:commentsIds>"#
    );
    let comments_cex = format!(
        r#"<w16cex:commentsExtensible xmlns:w16cex="{W16CEX_NS}">
                <w16cex:commentExtensible w16cex:durableId="99AABBCC" w16cex:dateUtc="2026-12-01T10:00:00Z" w16cex:task="1" w16cex:assignee="SecretAssignee" w16cex:assigneeUserId="assignee@corp.example" w16cex:providerId="AD">
                    <w16cex:reaction w16cex:type="like" w16cex:author="SecretReactor" w16cex:userId="reactor@corp.example" w16cex:providerId="MSA" w16cex:dateUtc="2026-12-01T10:01:00Z"/>
                </w16cex:commentExtensible>
            </w16cex:commentsExtensible>"#
    );
    let people = format!(
        r#"<w15:people xmlns:w15="{W15_NS}">
                <w15:person w15:author="SecretAuthor"><w15:presenceInfo w15:providerId="AD" w15:userId="secret@corp.example"/></w15:person>
                <w15:person w15:author="SecretReactor"><w15:presenceInfo w15:providerId="MSA" w15:userId="reactor@corp.example"/></w15:person>
            </w15:people>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/comments.xml".to_owned(), comments.as_bytes()),
        (
            "word/_rels/comments.xml.rels".to_owned(),
            comments_rels.as_bytes(),
        ),
        (
            "word/commentsExtended.xml".to_owned(),
            comments_ext.as_bytes(),
        ),
        ("word/commentsIds.xml".to_owned(), comments_ids.as_bytes()),
        (
            "word/commentsExtensible.xml".to_owned(),
            comments_cex.as_bytes(),
        ),
        ("word/people.xml".to_owned(), people.as_bytes()),
    ])
    .unwrap();
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

#[test]
fn privacy_audit_and_scrub_detect_and_remove_people_and_modern_comment_pii() {
    let pkg = build_modern_people_and_comments_pii_pkg();
    let before = audit_privacy_metadata(&pkg);
    assert!(before.has_findings());
    assert_eq!(before.people_count, 15);
    assert_eq!(before.comment_count, 1);

    // 1) Selective scrub of author/people settings strips people.xml + comment PII while keeping structural comments.
    let mut selective_store = TreePackageStore::new(pkg.clone());
    let selective_report = crate::scrub_privacy_metadata(
        &mut selective_store,
        &PrivacyScrubOptions {
            strip_printer_and_author_settings: true,
            ..PrivacyScrubOptions::default()
        },
        TransactionOptions::interactive(),
    )
    .expect("selective scrub");
    assert_eq!(selective_report.removed_people, 15);
    assert_eq!(selective_report.removed_comments, 0);
    assert_clean_zip_lacks(
        selective_store.package(),
        &[
            b"SecretAuthor",
            b"SecretAssignee",
            b"SecretReactor",
            b"secret@corp.example",
            b"assignee@corp.example",
            b"reactor@corp.example",
        ],
    );
    let after_selective = audit_privacy_metadata(selective_store.package());
    assert_eq!(after_selective.people_count, 0);
    assert_eq!(after_selective.comment_count, 1);

    // 2) Full scrub strips people.xml, comments, and all modern comment sidecars with zero remaining findings.
    let mut full_store = TreePackageStore::new(pkg);
    let full_report = crate::scrub_privacy_metadata(
        &mut full_store,
        &PrivacyScrubOptions::all(),
        TransactionOptions::interactive(),
    )
    .expect("full scrub");
    assert_eq!(full_report.removed_people, 2);
    assert_eq!(full_report.removed_comments, 1);
    assert!(!audit_privacy_metadata(full_store.package()).has_findings());
    assert_clean_zip_lacks(
        full_store.package(),
        &[
            b"SecretAuthor",
            b"SecretAssignee",
            b"SecretReactor",
            b"secret@corp.example",
            b"commentsIds",
            b"commentsExtensible",
            b"people.xml",
        ],
    );
}

#[test]
fn preserve_accessibility_properties_keeps_title_and_language_and_clears_privacy_check() {
    use super::core_part_has_privacy_metadata;

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
            <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
            <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
            <Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>
        </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
            <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
            <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>
        </Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"#
    );
    let make_pkg = |core: &str| {
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("docProps/core.xml".to_owned(), core.as_bytes()),
        ])
        .expect("zip");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open pkg")
            .0
    };

    let accessible_only = make_pkg(&format!(
        r#"<cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}">
            <dc:title>Annual Report</dc:title>
            <dc:language>en-US</dc:language>
        </cp:coreProperties>"#
    ));
    assert!(!core_part_has_privacy_metadata(&accessible_only));

    let with_subject = make_pkg(&format!(
        r#"<cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}">
            <dc:title>Annual Report</dc:title>
            <dc:language>en-US</dc:language>
            <dc:subject>Internal</dc:subject>
        </cp:coreProperties>"#
    ));
    assert!(core_part_has_privacy_metadata(&with_subject));

    let with_revision = make_pkg(&format!(
        r#"<cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}">
            <dc:title>Annual Report</dc:title>
            <cp:revision>4</cp:revision>
        </cp:coreProperties>"#
    ));
    assert!(core_part_has_privacy_metadata(&with_revision));

    let mut store = TreePackageStore::new(make_pkg(&format!(
        r#"<cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}" xmlns:dcterms="{DCTERMS_NS}" xmlns:xsi="{XSI_NS}">
            <dc:title>Annual Report</dc:title>
            <dc:language>en-US</dc:language>
            <dc:subject>Secret Subject</dc:subject>
            <dc:creator>Alice Secret</dc:creator>
            <cp:keywords>internal</cp:keywords>
            <dc:description>Private</dc:description>
            <cp:category>Restricted</cp:category>
            <cp:lastModifiedBy>Bob Reviewer</cp:lastModifiedBy>
            <dcterms:created xsi:type="dcterms:W3CDTF">2026-11-27T08:00:00Z</dcterms:created>
            <dcterms:modified xsi:type="dcterms:W3CDTF">2026-11-27T09:00:00Z</dcterms:modified>
        </cp:coreProperties>"#
    )));
    assert!(core_part_has_privacy_metadata(store.package()));

    let opts = PrivacyScrubOptions {
        preserve_accessibility_properties: true,
        ..PrivacyScrubOptions::all()
    };
    let report =
        crate::scrub_privacy_metadata(&mut store, &opts, TransactionOptions::interactive())
            .expect("scrub preserving accessibility");
    assert_eq!(report.cleared_core_fields, 8);
    assert!(!core_part_has_privacy_metadata(store.package()));
    assert_eq!(
        crate::read_core_properties(store.package())
            .title
            .as_deref(),
        Some("Annual Report")
    );
    assert_eq!(
        crate::read_core_language(store.package()).as_deref(),
        Some("en-US")
    );
    assert!(
        crate::read_core_properties(store.package())
            .creator
            .is_none()
    );

    store.undo().expect("undo scrub");
    assert!(core_part_has_privacy_metadata(store.package()));
    assert_eq!(
        crate::read_core_properties(store.package())
            .creator
            .as_deref(),
        Some("Alice Secret")
    );
}
