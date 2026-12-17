use super::*;

#[test]
fn adjacent_mailto_hyperlinks_preserve_individual_mention_displays() {
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, RELS_NS, W14_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
        REL_TYPE_COMMENTS, REL_TYPE_HYPERLINK, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES,
    };

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
            </Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:commentRangeStart w:id="1"/><w:r><w:t>Hi</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r></w:p></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:r="{RELS_NS}">
                <w:comment w:id="1" w:author="Alice">
                    <w:p w14:paraId="00000010">
                        <w:hyperlink r:id="rIdM1"><w:r><w:t>@Alice</w:t></w:r></w:hyperlink>
                        <w:hyperlink r:id="rIdM1"><w:r><w:t>@Bob</w:t></w:r></w:hyperlink>
                    </w:p>
                </w:comment>
            </w:comments>"#
    );
    let comments_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdM1" Type="{REL_TYPE_HYPERLINK}" Target="mailto:team@example.com" TargetMode="External"/></Relationships>"#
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
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let listed = list_comments(&pkg);
    assert_eq!(listed[0].mentions.len(), 2);
    assert_eq!(listed[0].mentions[0].display, "@Alice");
    assert_eq!(listed[0].mentions[1].display, "@Bob");
}
