use rocx_store::WML_NS;

use crate::line_break::{LayoutOptions, layout_document_full};
use crate::model::{BlockBox, TableBox};
use crate::tests::{build_test_pkg, bundled_measurer};

fn collect_tables(doc: &crate::DocumentLayout) -> Vec<(usize, &TableBox)> {
    let mut out = Vec::new();
    for (p_idx, page) in doc.pages.iter().enumerate() {
        for col in page.columns.iter() {
            for blk in col.blocks.iter() {
                if let BlockBox::Table(t) = blk {
                    out.push((p_idx, t.as_ref()));
                }
            }
        }
    }
    out
}

fn layout_wml(doc_body: &str, extra_styles: &str, compat_xml: &str) -> crate::DocumentLayout {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{doc_body}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style>{extra_styles}</w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{compat_xml}</w:settings>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout")
}

mod autofit_deduces_distributes;
mod bidi_visual_grid;
mod spans_vmerge_valign;
