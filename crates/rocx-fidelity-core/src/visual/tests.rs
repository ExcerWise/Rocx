use image::{Rgba, RgbaImage};

use super::{
    MAX_RASTERIZED_PDF_BYTES, PositionedLine, TILE_SIZE_PX, VisualCompareOptions,
    charge_raster_budget, compare_pdfs, compute_line_x_shifts, compute_pixel_diff_pct,
    compute_ssim, compute_text_similarity, compute_worst_tile_ssim, extract_pdf_all_text,
    is_blank_page, is_page_size_mismatch, normalize_text, pad_to_union, premul_to_straight_rgba,
};

fn build_minimal_pdf(text: &str) -> Vec<u8> {
    let stream = format!("BT /F1 14 Tf 72 720 Td ({text}) Tj ET");
    let objs = [
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_owned(),
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_owned(),
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n".to_owned(),
        "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_owned(),
        format!(
            "5 0 obj\n<< /Length {} >>\nstream\n{stream}\nendstream\nendobj\n",
            stream.len()
        ),
    ];
    let mut out = Vec::from(&b"%PDF-1.4\n"[..]);
    let mut offsets = Vec::with_capacity(objs.len());
    for obj in &objs {
        offsets.push(out.len());
        out.extend_from_slice(obj.as_bytes());
    }
    let xref_pos = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

#[test]
fn extract_pdf_all_text_reads_minimal_pdf() {
    let pdf = build_minimal_pdf("Hello fidelity core");
    let text = extract_pdf_all_text(&pdf).expect("extract text");
    assert_eq!(text, "Hello fidelity core");
}

#[test]
fn compare_pdfs_matches_identical_synthetic_pdf() {
    let pdf = build_minimal_pdf("Exact match test line");
    let dir = std::env::temp_dir().join(format!("rocx-fc-vis-{}", std::process::id()));
    let opts = VisualCompareOptions {
        dpi: 72,
        ssim_floor: 0.98,
        worst_tile_ssim_floor: 0.70,
        max_x_shift_pt: 6.0,
        save_all_diffs: false,
        diff_dir: &dir,
        report_root: &dir,
    };
    let cmp = compare_pdfs(&pdf, &pdf, &opts).expect("compare identical pdfs");
    assert!(cmp.page_count_match);
    assert!(cmp.page_sizes_match);
    assert!((cmp.min_ssim - 1.0).abs() < 1e-6);
    assert!((cmp.min_text_similarity - 1.0).abs() < 1e-6);
    assert_eq!(cmp.zero_text_pages, 0);
    assert_eq!(cmp.shifted_line_count, 0);
}

#[test]
fn image_and_text_metrics_handle_expected_cases() {
    let white = RgbaImage::from_pixel(64, 64, Rgba([255, 255, 255, 255]));
    let mut patterned = white.clone();
    for y in 0..32 {
        for x in 0..32 {
            patterned.put_pixel(x, y, Rgba([0, 0, 0, 255]));
        }
    }
    assert!(is_blank_page(&white));
    assert!(!is_blank_page(&patterned));
    assert!((compute_ssim(&white, &white) - 1.0).abs() < 1e-6);
    assert!(compute_worst_tile_ssim(&white, &patterned, TILE_SIZE_PX).unwrap() < 0.5);
    assert!(compute_pixel_diff_pct(&white, &patterned) > 20.0);
    assert!(!is_page_size_mismatch(612, 792, 613, 791, 72));
    assert!(is_page_size_mismatch(612, 792, 595, 842, 72));

    let small = RgbaImage::from_pixel(10, 10, Rgba([1, 2, 3, 255]));
    let (pa, pb) = pad_to_union(&small, &white);
    assert_eq!(pa.dimensions(), (64, 64));
    assert_eq!(pb.dimensions(), (64, 64));
    assert_eq!(premul_to_straight_rgba(&[128, 0, 0, 128])[0], 255);
    assert_eq!(normalize_text("  a\t b\n c "), "a b c");
    assert!((compute_text_similarity("alpha beta", "beta alpha") - 1.0).abs() < 1e-6);
    assert_eq!(compute_text_similarity("alpha", ""), 0.0);

    let base_line = PositionedLine {
        page_index: 0,
        min_x_pt: 72.0,
        max_x_pt: 200.0,
        y_pt: 100.0,
        text: "Unique shifted line text".to_owned(),
    };
    let shifted_line = PositionedLine {
        min_x_pt: 92.0,
        max_x_pt: 220.0,
        ..base_line.clone()
    };
    let (max_shift, count, samples) = compute_line_x_shifts(&[base_line], &[shifted_line], 6.0);
    assert!((max_shift - 20.0).abs() < 1e-6);
    assert_eq!(count, 1);
    assert_eq!(samples.len(), 1);
}

#[test]
fn charge_raster_budget_enforces_cap_and_overflow() {
    let mut total = 0_usize;
    charge_raster_budget(&mut total, 1_275, 1_650, 0).expect("single letter page fits");
    assert_eq!(total, 1_275 * 1_650 * 4);

    let mut near_cap = MAX_RASTERIZED_PDF_BYTES - 16;
    assert!(charge_raster_budget(&mut near_cap, 2, 2, 1).is_ok());
    assert_eq!(near_cap, MAX_RASTERIZED_PDF_BYTES);
    assert!(charge_raster_budget(&mut near_cap, 1, 1, 2).is_err());

    let mut overflow_total = 0_usize;
    assert!(charge_raster_budget(&mut overflow_total, u32::MAX, u32::MAX, 0).is_err());
}
