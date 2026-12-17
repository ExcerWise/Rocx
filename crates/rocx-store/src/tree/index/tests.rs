use rocx_contracts::{PartId, ResourceLimits};

use super::PartIndex;
use crate::errors::WarningCollector;
use crate::namespaces::{PIC_NS, WML_NS, WP_NS};
use crate::tree::classify::build_ooxml_part;
use crate::xml::read_xml_bounded;

#[test]
fn indexes_paragraphs_tables_drawings_sdts_and_bookmarks_in_preorder() {
    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="{PIC_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
              <w:body>
                <w:bookmarkStart w:id="1" w:name="Intro"/>
                <w:p><w:r><w:t>Hello</w:t></w:r></w:p>
                <w:bookmarkEnd w:id="1"/>
                <w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent><w:p><w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><wp:docPr id="1" name="Img"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="a"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:sdtContent></w:sdt>
                <w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
              </w:body>
            </w:document>"#
    );
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
    let mut warnings = WarningCollector::new(100);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
        &raw,
        &mut warnings,
    )
    .expect("build part");

    let index = PartIndex::build(&part);
    // 3 authored paragraphs + 1 trailing story-end paragraph after trailing table = 4
    assert_eq!(index.paragraphs().len(), 4);
    assert_eq!(index.tables().len(), 1);
    assert_eq!(index.drawings().len(), 1);
    assert_eq!(index.content_controls().len(), 1);
    assert!(index.bookmark("Intro").is_some());
    assert_eq!(index.paragraph_ordinal(index.paragraphs()[2]), Some(2));
    let body = part.root.children[0].as_element().unwrap();
    assert_eq!(index.story_root_of(index.paragraphs()[2]), Some(body.id));
}
