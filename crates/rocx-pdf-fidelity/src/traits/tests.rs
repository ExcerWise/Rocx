use image::{Rgba, RgbaImage};
use rocx_fidelity_core::visual::{PositionedLine, RenderedBaseline};

use super::{classify_pdf_traits, fallback_traits};

fn minimal_pdf(extra_catalog: &str, media_box: &str) -> Vec<u8> {
    let objs = [
        format!("1 0 obj\n<< /Type /Catalog /Pages 2 0 R {extra_catalog}>>\nendobj\n"),
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_owned(),
        format!(
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox {media_box} /Contents 4 0 R >>\nendobj\n"
        ),
        "4 0 obj\n<< /Length 0 >>\nstream\n\nendstream\nendobj\n".to_owned(),
    ];
    let mut out = Vec::from(&b"%PDF-1.4\n"[..]);
    let mut offs = Vec::new();
    for o in &objs {
        offs.push(out.len());
        out.extend_from_slice(o.as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in offs {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

#[test]
fn detects_tagged_landscape_scripts_rtl_and_columns() {
    let pdf = minimal_pdf(
        "/StructTreeRoot << /Type /StructTreeRoot >> ",
        "[0 0 792 612]",
    );
    let img = RgbaImage::from_pixel(10, 10, Rgba([255, 255, 255, 255]));
    let lines = (0..4)
        .flat_map(|row| {
            [
                PositionedLine {
                    page_index: 0,
                    min_x_pt: 50.0,
                    max_x_pt: 150.0,
                    y_pt: 100.0 + f64::from(row) * 12.0,
                    text: "left col text".to_owned(),
                },
                PositionedLine {
                    page_index: 0,
                    min_x_pt: 300.0,
                    max_x_pt: 420.0,
                    y_pt: 100.0 + f64::from(row) * 12.0,
                    text: "right col text".to_owned(),
                },
            ]
        })
        .collect();
    let baseline = RenderedBaseline {
        pages: vec![img],
        texts: vec!["Hello Привет مرحبا বাংলা".to_owned()],
        lines,
    };
    let traits = classify_pdf_traits(&pdf, &baseline, Some("AE"));
    assert!(traits.tagged);
    assert!(traits.landscape);
    assert!(traits.multi_column_or_tabular);
    assert!(traits.has_rtl);
    assert!(!traits.scanned_or_image_only);
    assert!(traits.tags.contains(&"script_latin".to_owned()));
    assert!(traits.tags.contains(&"script_cyrillic".to_owned()));
    assert!(traits.tags.contains(&"script_arabic".to_owned()));
    assert!(traits.tags.contains(&"script_bengali".to_owned()));
    assert!(traits.tags.contains(&"rtl".to_owned()));
    assert!(traits.tags.contains(&"country:AE".to_owned()));
}

#[test]
fn detects_scanned_and_encrypted_fallback_traits() {
    let pdf = minimal_pdf("", "[0 0 612 792]");
    let baseline = RenderedBaseline {
        pages: vec![RgbaImage::from_pixel(10, 10, Rgba([255, 255, 255, 255]))],
        texts: vec!["  ".to_owned()],
        lines: Vec::new(),
    };
    let scanned = classify_pdf_traits(&pdf, &baseline, None);
    assert!(scanned.scanned_or_image_only);
    assert!(!scanned.tagged);

    let enc = fallback_traits(true, Some("br"));
    assert!(enc.encrypted);
    assert!(enc.tags.contains(&"encrypted".to_owned()));
    assert!(enc.tags.contains(&"country:BR".to_owned()));
}
