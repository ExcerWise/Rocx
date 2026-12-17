use super::*;

#[test]
fn rejects_encrypted_pdf_with_encrypted_document_unsupported() {
    // 1) User-password protected PDF -> LoadPdfError::Decryption(PasswordProtected).
    let user_pwd_pdf = build_minimal_pdf(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_owned(),
            format!(
                "<< /Filter /Standard /V 2 /R 3 /Length 128 /P -4 /O <{}> /U <{}> >>",
                "AA".repeat(32),
                "BB".repeat(32)
            ),
        ],
        1,
        "/Encrypt 4 0 R /ID [<0123456789ABCDEF> <0123456789ABCDEF>] ",
    );
    let err = import_pdf_to_docx(&user_pwd_pdf, &ImportOptions::default())
        .expect_err("user-password PDF must be rejected");
    assert!(err.is_encrypted_document(), "got {err:?}");

    // 2) Owner-password-only PDF (empty user password): hayro-syntax decrypts with "",
    //    so the R8 trust boundary must inspect the trailer /Encrypt entry explicitly.
    let salt = [0_u8; 8];
    let u_hash: [u8; 32] = Sha256::digest(salt).into();
    let mut u_entry = Vec::with_capacity(48);
    u_entry.extend_from_slice(&u_hash);
    u_entry.extend_from_slice(&salt);
    u_entry.extend_from_slice(&salt);
    let zero32 = hex_encode(&[0_u8; 32]);
    let zero48 = hex_encode(&[0_u8; 48]);
    let u_hex = hex_encode(&u_entry);
    let owner_only_pdf = build_minimal_pdf(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_owned(),
            format!(
                "<< /Filter /Standard /V 5 /R 5 /Length 256 /P -4 /O <{zero48}> /OE <{zero32}> /U <{u_hex}> /UE <{zero32}> /CF << /StdCF << /CFM /AESV3 /Length 32 >> >> /StmF /StdCF /StrF /StdCF >>"
            ),
        ],
        1,
        "/Encrypt 4 0 R /ID [<0011223344556677> <0011223344556677>] ",
    );
    assert!(
        hayro_syntax::Pdf::new(Arc::new(owner_only_pdf.clone())).is_ok(),
        "fixture must validate hayro-syntax empty-password decryption path"
    );
    let owner_err = import_pdf_to_docx(&owner_only_pdf, &ImportOptions::default())
        .expect_err("owner-only /Encrypt PDF must still be rejected");
    assert!(owner_err.is_encrypted_document(), "got {owner_err:?}");

    // 3) Leading-byte-shifted PDF 1.5+ /Type /XRef stream with owner-only /Encrypt
    //    (without any `trailer` keyword), tested with both shifted and fallback startxref.
    let encrypt_obj = format!(
        "<< /Filter /Standard /V 5 /R 5 /Length 256 /P -4 /O <{zero48}> /OE <{zero32}> /U <{u_hex}> /UE <{zero32}> /CF << /StdCF << /CFM /AESV3 /Length 32 >> >> /StmF /StdCF /StrF /StdCF >>"
    );
    for force_fallback in [false, true] {
        let xref_stream_pdf = build_shifted_xref_stream_pdf(
            b"LEADING_GARBAGE_BYTES_",
            &[
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
                &encrypt_obj,
            ],
            force_fallback,
        );
        assert!(
            hayro_syntax::Pdf::new(Arc::new(xref_stream_pdf.clone())).is_ok(),
            "fixture must validate hayro-syntax fallback/empty-password decryption path (force_fallback={force_fallback})"
        );
        let err = import_pdf_to_docx(&xref_stream_pdf, &ImportOptions::default())
            .expect_err("leading-shifted /Type /XRef encrypted PDF must be rejected");
        assert!(err.is_encrypted_document(), "got {err:?}");
    }

    // 4) Hex-escaped `/Encryp#74` inside a fallback /Type /XRef stream.
    let escaped_encrypt_pdf = build_shifted_xref_stream_pdf_with_name(
        b"PAD_",
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
            &encrypt_obj,
        ],
        "/Encryp#74",
        true,
    );
    assert!(
        hayro_syntax::Pdf::new(Arc::new(escaped_encrypt_pdf.clone())).is_ok(),
        "fixture must validate hayro-syntax hex-escaped /Encryp#74 fallback decryption"
    );
    let escaped_err = import_pdf_to_docx(&escaped_encrypt_pdf, &ImportOptions::default())
        .expect_err("hex-escaped /Encryp#74 in fallback /XRef must be rejected");
    assert!(escaped_err.is_encrypted_document(), "got {escaped_err:?}");
}

#[test]
fn fallback_encrypt_scan_is_linear_on_hostile_comment_sequences_and_honors_cancel() {
    // Construct > 600 KiB valid PDF whose stream contains dense `<<%`, `<<%\n`, and `<<%>>`
    // patterns that would trigger quadratic O(N * 64 KiB) rescanning under naive `<<` probing.
    let mut hostile_payload = Vec::with_capacity(640 * 1024);
    for _ in 0..70_000 {
        hostile_payload.extend_from_slice(b"<<%");
    }
    for _ in 0..50_000 {
        hostile_payload.extend_from_slice(b"<<%\n");
    }
    for _ in 0..50_000 {
        hostile_payload.extend_from_slice(b"<<%>>");
    }
    let stream_header = format!("<< /Length {} >>\nstream\n", hostile_payload.len());
    let mut stream_obj = stream_header.into_bytes();
    stream_obj.extend_from_slice(&hostile_payload);
    stream_obj.extend_from_slice(b"\nendstream");

    let mut pdf = Vec::from(b"%PDF-1.7\n".as_slice());
    let obj_bodies: Vec<&[u8]> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R >>",
        &stream_obj,
    ];
    let mut offsets = Vec::with_capacity(obj_bodies.len());
    for (idx, body) in obj_bodies.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", idx + 1).as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref_pos = pdf.len();
    pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \r\n");
    for off in offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \r\n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n").as_bytes(),
    );

    let started = std::time::Instant::now();
    let res = import_pdf_to_docx(&pdf, &ImportOptions::default())
        .expect("hostile <<% comment payload in valid unencrypted PDF must finish linearly");
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "fallback encrypt scan took too long: {elapsed:?}"
    );
    assert!(res.lossy_source);

    // Verify periodic cancellation check inside `scan_fallback_trailers_for_encrypt` even on < 20 KiB input.
    let small_pdf = build_minimal_pdf(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_owned(),
        ],
        1,
        "",
    );
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = super::super::scan_fallback_trailers_for_encrypt(&small_pdf, &cancel)
        .expect_err("cancelled fallback encrypt scan must return Cancelled immediately");
    assert_eq!(err, IoError::Cancelled);
}

#[test]
fn hostile_literal_escapes_and_deep_nested_dicts_finish_linearly() {
    // 1) >= 512 KiB of `(\` inside `<< ... >>` wrapped in `1 0 obj << ... >>`, both as valid PDF and via fallback scan.
    let mut backslash_payload = Vec::with_capacity(600 * 1024);
    backslash_payload.extend_from_slice(b"1 0 obj << ");
    for _ in 0..270_000 {
        backslash_payload.extend_from_slice(b"(\\");
    }
    backslash_payload.extend_from_slice(b" >> endobj\n");
    let started = std::time::Instant::now();
    let found = super::super::scan_fallback_trailers_for_encrypt(
        &backslash_payload,
        &CancellationToken::new(),
    )
    .expect("unencrypted hostile literal backslash stream must succeed");
    assert!(!found);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "backslash scan stalled: {:?}",
        started.elapsed()
    );

    // 2) 255-deep nested `<< ... >>` blocks repeated across ~260 KiB inside `obj << ... >>` with `#` escapes.
    let mut nested_block = String::from("99 0 obj ");
    for _ in 0..255 {
        nested_block.push_str("<< /#41 ");
    }
    nested_block.push('1');
    for _ in 0..255 {
        nested_block.push_str(" >>");
    }
    nested_block.push_str(" endobj\n");
    let repeat_count = (260 * 1024) / nested_block.len() + 1;
    let mut deep_payload = Vec::with_capacity(repeat_count * nested_block.len());
    for _ in 0..repeat_count {
        deep_payload.extend_from_slice(nested_block.as_bytes());
    }
    let started_deep = std::time::Instant::now();
    let found_deep =
        super::super::scan_fallback_trailers_for_encrypt(&deep_payload, &CancellationToken::new())
            .expect("255-deep nested dicts must finish linearly");
    assert!(!found_deep);
    assert!(
        started_deep.elapsed() < std::time::Duration::from_secs(1),
        "255-deep scan stalled: {:?}",
        started_deep.elapsed()
    );

    // 3) Full `import_pdf_to_docx` on an Invalid PDF packed with > 512 KiB of `1 0 obj << (\` finishes cleanly.
    let mut invalid_hostile = Vec::from(b"%PDF-1.7\n".as_slice());
    invalid_hostile.extend_from_slice(&backslash_payload);
    invalid_hostile.extend_from_slice(b"%%EOF\n");
    let started_inv = std::time::Instant::now();
    let inv_res = import_pdf_to_docx(&invalid_hostile, &ImportOptions::default());
    assert!(matches!(inv_res, Err(IoError::PdfImport(_))));
    assert!(
        started_inv.elapsed() < std::time::Duration::from_secs(1),
        "invalid hostile fallback stalled: {:?}",
        started_inv.elapsed()
    );
}

#[test]
fn rejects_encrypted_fallback_with_adversarial_prefix_comments_and_oversized_strings() {
    let mut ctx_salt = [0_u8; 8];
    ctx_salt.copy_from_slice(b"SALTSALT");
    let mut u_hash = [0_u8; 32];
    u_hash.copy_from_slice(&Sha256::digest(ctx_salt));
    let mut u_entry = Vec::with_capacity(48);
    u_entry.extend_from_slice(&u_hash);
    u_entry.extend_from_slice(&ctx_salt);
    u_entry.extend_from_slice(&ctx_salt);
    let zero32 = hex_encode(&[0_u8; 32]);
    let zero48 = hex_encode(&[0_u8; 48]);
    let u_hex = hex_encode(&u_entry);
    let encrypt_obj = format!(
        "<< /Filter /Standard /V 5 /R 5 /Length 256 /P -4 /O <{zero48}> /OE <{zero32}> /U <{u_hex}> /UE <{zero32}> /CF << /StdCF << /CFM /AESV3 /Length 32 >> >> /StmF /StdCF /StrF /StdCF >>"
    );

    // Case A: unclosed `<<(` in preceding comment/stream + `% endstream >>` inside /XRef dict.
    let mut pdf_a = build_shifted_xref_stream_pdf_with_extra(
        b"% <<(\n",
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
            &encrypt_obj,
        ],
        "% ignore endstream >> comment before real encrypt\n",
        true,
    );
    // Append balancing `)` inside trailing comment after /XRef to also ensure pre-trailer unclosed `<<(` never skips /XRef.
    pdf_a.extend_from_slice(b"% )\n");
    assert!(hayro_syntax::Pdf::new(Arc::new(pdf_a.clone())).is_ok());
    let err_a = import_pdf_to_docx(&pdf_a, &ImportOptions::default())
        .expect_err("encrypted PDF preceded by <<( and % endstream >> must fail");
    assert!(err_a.is_encrypted_document(), "got {err_a:?}");

    // Case B: > 2_048-byte literal string containing `>>` before `/Encrypt` inside fallback /XRef.
    let big_literal = format!("/ExtraLit ({}>>) ", "A".repeat(2_500));
    let pdf_b = build_shifted_xref_stream_pdf_with_extra(
        b"PAD_",
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
            &encrypt_obj,
        ],
        &big_literal,
        true,
    );
    assert!(hayro_syntax::Pdf::new(Arc::new(pdf_b.clone())).is_ok());
    let err_b = import_pdf_to_docx(&pdf_b, &ImportOptions::default())
        .expect_err("encrypted fallback PDF with >2KB literal string >> must fail");
    assert!(err_b.is_encrypted_document(), "got {err_b:?}");

    // Case C: > 2_048-byte hex string without spaces (`>>>` at close) before/around `/Encrypt`.
    let big_hex = format!("/BigHex <{}> ", "0123456789ABCDEF".repeat(160));
    let mut pdf_c = build_shifted_xref_stream_pdf_with_extra(
        b"PAD_",
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
            &encrypt_obj,
        ],
        &big_hex,
        true,
    );
    // Also test direct `>>>` hex-string-immediately-before-dict-close case in `fallback_encrypt_scan`.
    let trailer_triple_gt = format!(
        "%PDF-1.7\n1 0 obj << /Length 0 >>\nstream\nendstream\nendobj\ntrailer << /Root 1 0 R /Encrypt 4 0 R /TailHex <{}>>>\n%%EOF\n",
        "0123456789ABCDEF".repeat(160)
    );
    assert!(
        super::super::scan_fallback_trailers_for_encrypt(
            trailer_triple_gt.as_bytes(),
            &CancellationToken::new(),
        )
        .expect("scan triple gt")
    );
    let _ = &mut pdf_c;
    assert!(hayro_syntax::Pdf::new(Arc::new(pdf_c.clone())).is_ok());
    let err_c = import_pdf_to_docx(&pdf_c, &ImportOptions::default())
        .expect_err("encrypted fallback PDF with >2KB hex string must fail");
    assert!(err_c.is_encrypted_document(), "got {err_c:?}");
}

#[test]
fn rejects_non_pdf_or_oversized_pdf_cleanly() {
    let bad_header = b"not a pdf document at all";
    assert!(matches!(
        import_pdf_to_docx(bad_header, &ImportOptions::default()),
        Err(IoError::PdfImport(_))
    ));

    let truncated = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog";
    assert!(matches!(
        import_pdf_to_docx(truncated, &ImportOptions::default()),
        Err(IoError::PdfImport(_))
    ));

    // Exceeds MAX_PDF_BYTES.
    let oversized = vec![b' '; MAX_PDF_BYTES + 1];
    assert!(matches!(
        import_pdf_to_docx(&oversized, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    // Exceeds MAX_PDF_PAGES.
    let mut objects = vec!["<< /Type /Catalog /Pages 2 0 R >>".to_owned()];
    let page_count = MAX_PDF_PAGES + 1;
    let kids: String = (0..page_count)
        .map(|i| format!("{} 0 R", i + 3))
        .collect::<Vec<_>>()
        .join(" ");
    objects.push(format!(
        "<< /Type /Pages /Kids [{kids}] /Count {page_count} >>"
    ));
    for _ in 0..page_count {
        objects.push("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_owned());
    }
    let too_many_pages_pdf = build_minimal_pdf(&objects, 1, "");
    assert!(matches!(
        import_pdf_to_docx(&too_many_pages_pdf, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    // Cancellation honored cleanly.
    let token = CancellationToken::new();
    token.cancel();
    let valid_pdf = build_minimal_pdf(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_owned(),
        ],
        1,
        "",
    );
    assert_eq!(
        import_pdf_to_docx(
            &valid_pdf,
            &ImportOptions {
                cancel: token,
                ..ImportOptions::default()
            },
        )
        .expect_err("cancelled import"),
        IoError::Cancelled
    );
}

#[test]
fn imports_exported_pdf_recovering_headings_runs_and_embedded_png() {
    let png_bytes = build_sample_png_bytes();
    let src_pkg = build_test_docx_with_headings_runs_and_png(&png_bytes);
    let export_ctx = ExportContext {
        package: &src_pkg,
        layout: None,
        fonts: None,
    };
    let (pdf_bytes, export_warnings) =
        export_document_to_pdf(&export_ctx, &ExportOptions::default()).expect("export pdf");
    assert!(export_warnings.is_empty(), "warnings: {export_warnings:?}");

    let imported =
        import_pdf_to_docx(&pdf_bytes, &ImportOptions::default()).expect("import exported pdf");
    assert_eq!(imported.format, FormatId::Pdf);
    assert!(imported.lossy_source);
    imported
        .package
        .validate_invariants()
        .expect("imported package valid");

    let saved = imported.package.to_bytes().expect("save docx");
    let (reopened, reopen_warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen docx");
    assert!(reopen_warnings.is_empty());
    assert!(
        diff_semantic_digests(
            &semantic_digest(&imported.package),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );

    let doc_root = &imported.package.main_part().root;
    let mut paragraphs = Vec::new();
    collect_kind(doc_root, NodeKind::Paragraph, &mut paragraphs);

    let h1_found = paragraphs.iter().any(|p| {
        paragraph_style_id(p) == Some("Heading1")
            && project_final_paragraph_text(p).contains("Primary Report Title")
    });
    let h2_found = paragraphs.iter().any(|p| {
        paragraph_style_id(p) == Some("Heading2")
            && project_final_paragraph_text(p).contains("Executive Overview")
    });
    assert!(h1_found, "expected recovered Heading1");
    assert!(h2_found, "expected recovered Heading2");

    let mut bolds = Vec::new();
    let mut italics = Vec::new();
    let mut colors = Vec::new();
    collect_elements(doc_root, "b", &mut bolds);
    collect_elements(doc_root, "i", &mut italics);
    collect_elements(doc_root, "color", &mut colors);
    assert!(!bolds.is_empty(), "expected recovered bold run");
    assert!(!italics.is_empty(), "expected recovered italic run");
    assert!(
        colors.iter().any(|c| c.wml_attr("val") == Some("B22222")),
        "expected recovered B22222 color run, got {colors:?}"
    );

    let media_part_id = PartId::new("word/media/pdf_img_001.png").unwrap();
    let extracted_png = imported
        .package
        .raw_part(&media_part_id)
        .expect("expected word/media/pdf_img_001.png");
    let decoded = image::load_from_memory(extracted_png).expect("valid PNG");
    assert_eq!(decoded.width(), 16);
    assert_eq!(decoded.height(), 12);
}

#[test]
fn scanned_image_only_pdf_preserves_image_and_emits_no_ocr_loss_warning() {
    // 4x3 RGB image XObject with zero text operators on the page.
    let mut raw_rgb = Vec::with_capacity(4 * 3 * 3);
    for idx in 0..12_u8 {
        raw_rgb.extend_from_slice(&[idx * 20, 120, 255 - idx * 15]);
    }
    let img_stream = format!(
        "<< /Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n{}\nendstream",
        raw_rgb.len(),
        String::from_utf8_lossy(&raw_rgb)
    );
    // Note: build raw byte stream safely since raw_rgb may exceed 127.
    let mut pdf = Vec::from(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".as_slice());
    let mut offsets = Vec::new();
    let mut push_obj = |body: &[u8]| {
        offsets.push(pdf.len());
        let num = offsets.len();
        pdf.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    };
    push_obj(b"<< /Type /Catalog /Pages 2 0 R >>");
    push_obj(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    push_obj(
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Im1 4 0 R >> >> /Contents 5 0 R >>",
        );
    let mut img_obj = format!(
            "<< /Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n",
            raw_rgb.len()
        )
        .into_bytes();
    img_obj.extend_from_slice(&raw_rgb);
    img_obj.extend_from_slice(b"\nendstream");
    push_obj(&img_obj);
    let content = b"q 200 0 0 150 72 500 cm /Im1 Do Q";
    let content_obj = format!(
        "<< /Length {} >>\nstream\n{}\nendstream",
        content.len(),
        std::str::from_utf8(content).unwrap()
    );
    push_obj(content_obj.as_bytes());
    let _ = img_stream;

    let xref_pos = pdf.len();
    let total = offsets.len() + 1;
    pdf.extend_from_slice(format!("xref\n0 {total}\n0000000000 65535 f \r\n").as_bytes());
    for off in offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \r\n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size {total} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n")
            .as_bytes(),
    );

    let imported = import_pdf_to_docx(&pdf, &ImportOptions::default()).expect("import scanned pdf");
    assert!(imported.lossy_source);
    imported
        .package
        .validate_invariants()
        .expect("valid package");

    let media_part_id = PartId::new("word/media/pdf_img_001.png").unwrap();
    let extracted_png = imported
        .package
        .raw_part(&media_part_id)
        .expect("expected embedded image");
    let decoded = image::load_from_memory(extracted_png).expect("valid PNG");
    assert_eq!(decoded.width(), 4);
    assert_eq!(decoded.height(), 3);

    assert!(
        imported.warnings.iter().any(|w| {
            w.kind == ImportWarningKind::Loss
                && w.message.contains("OCR")
                && w.message.to_ascii_lowercase().contains("disabled")
        }),
        "expected explicit no-OCR Loss warning, got {:?}",
        imported.warnings
    );
}

#[test]
fn rejects_decoy_clean_trailer_with_malformed_xref_and_fallback_encrypt() {
    let encrypt_obj = build_r5_encrypt_dict_with_owner_password(b"secret-owner");
    let base_objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_owned(),
    ];

    // Compute offsets of 1..=3 in `%PDF-1.7\n` layout.
    let mut prefix = Vec::from(b"%PDF-1.7\n".as_slice());
    let mut offsets = Vec::new();
    for (idx, body) in base_objects.iter().enumerate() {
        offsets.push(prefix.len());
        prefix.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", idx + 1).as_bytes());
    }

    // Case (a1): 21-byte classic xref entries (` \r\n`) + decoy clean trailer.
    let xref_21 = format!(
        "xref\n0 4\n0000000000 65535 f \r\n{:010} 00000 n \r\n{:010} 00000 n \r\n{:010} 00000 n \r\n",
        offsets[0], offsets[1], offsets[2]
    );
    let pdf_21 = wrap_decoy_xref_with_fallback_encrypt(
        &base_objects,
        &encrypt_obj,
        &xref_21,
        "<< /Size 4 /Root 1 0 R >>",
    );
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_21);
    let err_21 = import_pdf_to_docx(&pdf_21, &ImportOptions::default())
        .expect_err("21-byte decoy xref must not bypass R8 via fallback");
    assert!(err_21.is_encrypted_document(), "case a1 got {err_21:?}");

    // Case (a2): 19-byte `\n` entries + `%` comment between xref table and trailer.
    let xref_comment = format!(
        "xref\n0 4\n0000000000 65535 f\n{:010} 00000 n\n{:010} 00000 n\n{:010} 00000 n\n% comment before trailer\n",
        offsets[0], offsets[1], offsets[2]
    );
    let pdf_comment = wrap_decoy_xref_with_fallback_encrypt(
        &base_objects,
        &encrypt_obj,
        &xref_comment,
        "<< /Size 4 /Root 1 0 R >>",
    );
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_comment);
    let err_comment = import_pdf_to_docx(&pdf_comment, &ImportOptions::default())
        .expect_err("19-byte/comment decoy xref must not bypass R8 via fallback");
    assert!(
        err_comment.is_encrypted_document(),
        "case a2 got {err_comment:?}"
    );

    // Case (b): exact 20-byte entry for root_obj (obj 1) followed by malformed entry after root_obj.
    let xref_bad_after_root = format!(
        "xref\n0 4\n0000000000 65535 f \n{:010} 00000 n \nBAD_ENTRY_00000 n \n{:010} 00000 n \n",
        offsets[0], offsets[2]
    );
    let pdf_bad_after_root = wrap_decoy_xref_with_fallback_encrypt(
        &base_objects,
        &encrypt_obj,
        &xref_bad_after_root,
        "<< /Size 4 /Root 1 0 R >>",
    );
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_bad_after_root);
    let err_bad_after = import_pdf_to_docx(&pdf_bad_after_root, &ImportOptions::default())
        .expect_err("malformed entry after root_obj must not bypass R8");
    assert!(
        err_bad_after.is_encrypted_document(),
        "case b got {err_bad_after:?}"
    );

    // Case (c): negative `/Prev -1` in exact 20-byte decoy xref.
    let xref_20 = format!(
        "xref\n0 4\n0000000000 65535 f \n{:010} 00000 n \n{:010} 00000 n \n{:010} 00000 n \n",
        offsets[0], offsets[1], offsets[2]
    );
    let pdf_neg_prev = wrap_decoy_xref_with_fallback_encrypt(
        &base_objects,
        &encrypt_obj,
        &xref_20,
        "<< /Size 4 /Root 1 0 R /Prev -1 >>",
    );
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_neg_prev);
    let err_neg_prev = import_pdf_to_docx(&pdf_neg_prev, &ImportOptions::default())
        .expect_err("negative /Prev decoy xref must not bypass R8");
    assert!(
        err_neg_prev.is_encrypted_document(),
        "case c got {err_neg_prev:?}"
    );

    // Case (d): primary trailer lacks `/Root` and chains via `/Prev` to older clean xref with `/Root`.
    let mut pdf_prev_root = prefix.clone();
    pdf_prev_root.extend_from_slice(format!("4 0 obj\n{encrypt_obj}\nendobj\n").as_bytes());
    let prev_xref_pos = pdf_prev_root.len();
    pdf_prev_root.extend_from_slice(xref_20.as_bytes());
    pdf_prev_root.extend_from_slice(b"trailer\n<< /Size 4 /Root 1 0 R >>\n");
    let main_xref_pos = pdf_prev_root.len();
    pdf_prev_root.extend_from_slice(xref_20.as_bytes());
    pdf_prev_root
        .extend_from_slice(format!("trailer\n<< /Size 4 /Prev {prev_xref_pos} >>\n").as_bytes());
    pdf_prev_root.extend_from_slice(
        b"<< /Root 1 0 R /Encrypt 4 0 R /ID [<0011223344556677> <0011223344556677>] >>\n",
    );
    pdf_prev_root.extend_from_slice(format!("startxref\n{main_xref_pos}\n%%EOF\n").as_bytes());
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_prev_root);
    let err_prev_root = import_pdf_to_docx(&pdf_prev_root, &ImportOptions::default())
        .expect_err("primary trailer lacking /Root must not return CleanChain");
    assert!(
        err_prev_root.is_encrypted_document(),
        "case d got {err_prev_root:?}"
    );

    // Case (e): circular /Prev loop + non-delimited `startxref 100foo`.
    let mut pdf_cycle = prefix.clone();
    pdf_cycle.extend_from_slice(format!("4 0 obj\n{encrypt_obj}\nendobj\n").as_bytes());
    let cycle_xref_pos = pdf_cycle.len();
    pdf_cycle.extend_from_slice(xref_20.as_bytes());
    pdf_cycle.extend_from_slice(
        format!("trailer\n<< /Size 4 /Root 1 0 R /Prev {cycle_xref_pos} >>\n").as_bytes(),
    );
    pdf_cycle.extend_from_slice(
        b"<< /Root 1 0 R /Encrypt 4 0 R /ID [<0011223344556677> <0011223344556677>] >>\n",
    );
    pdf_cycle.extend_from_slice(format!("startxref\n{cycle_xref_pos}\n%%EOF\n").as_bytes());
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_cycle);
    let err_cycle = import_pdf_to_docx(&pdf_cycle, &ImportOptions::default())
        .expect_err("circular /Prev must not return CleanChain");
    assert!(
        err_cycle.is_encrypted_document(),
        "case e cycle got {err_cycle:?}"
    );

    let mut pdf_bad_startxref = wrap_decoy_xref_with_fallback_encrypt(
        &base_objects,
        &encrypt_obj,
        &xref_20,
        "<< /Size 4 /Root 1 0 R >>",
    );
    if let Some(sx_rel) = super::super::rfind_subslice(&pdf_bad_startxref, b"startxref\n") {
        let eof_pos = super::super::rfind_subslice(&pdf_bad_startxref, b"%%EOF").unwrap();
        let mut patched = pdf_bad_startxref[..sx_rel].to_vec();
        let xref_off =
            super::super::rfind_subslice(&pdf_bad_startxref, b"xref\n0 4").expect("xref pos");
        patched.extend_from_slice(format!("startxref\n{xref_off}foo\n").as_bytes());
        patched.extend_from_slice(&pdf_bad_startxref[eof_pos..]);
        pdf_bad_startxref = patched;
    }
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_bad_startxref);
    let err_bad_sx = import_pdf_to_docx(&pdf_bad_startxref, &ImportOptions::default())
        .expect_err("non-delimited startxref must not return CleanChain");
    assert!(
        err_bad_sx.is_encrypted_document(),
        "case e bad startxref got {err_bad_sx:?}"
    );

    // Case (f): leading space before `1 0 obj` at xref offset returns Unverified (not CleanChain),
    // direct `/Pages <<>>` at catalog offset triggers fallback & rejects encrypted PDF,
    // and broken `/Type /XRef` in `/Prev` triggers fallback & rejects encrypted PDF.
    let xref_ws_root = format!(
        "xref\n0 4\n0000000000 65535 f \n{:010} 00000 n \n{:010} 00000 n \n{:010} 00000 n \n",
        offsets[0] - 1,
        offsets[1],
        offsets[2]
    );
    let pdf_ws_root = build_strict_20byte_pdf_with_raw_xref(&base_objects, &xref_ws_root, 1);
    assert_eq!(
        super::super::preflight_pdf_bytes(&pdf_ws_root, &CancellationToken::new())
            .expect("preflight ws root"),
        super::super::XrefEncryptCheck::Unverified
    );

    let mut pdf_direct_pages = Vec::from(b"%PDF-1.7\n".as_slice());
    let bad_root_off = pdf_direct_pages.len();
    pdf_direct_pages
        .extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages << /Count 0 >> >>\nendobj\n");
    let pages_off = pdf_direct_pages.len();
    pdf_direct_pages
        .extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");
    let page_off = pdf_direct_pages.len();
    pdf_direct_pages.extend_from_slice(
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>\nendobj\n",
    );
    let enc_off = pdf_direct_pages.len();
    pdf_direct_pages.extend_from_slice(format!("4 0 obj\n{encrypt_obj}\nendobj\n").as_bytes());
    // Second 1 0 obj with valid `/Pages 2 0 R` picked up when `hayro::fallback` repairs.
    pdf_direct_pages.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
    let direct_xref_pos = pdf_direct_pages.len();
    pdf_direct_pages.extend_from_slice(
            format!(
                "xref\n0 5\n0000000000 65535 f \n{bad_root_off:010} 00000 n \n{pages_off:010} 00000 n \n{page_off:010} 00000 n \n{enc_off:010} 00000 n \ntrailer\n<< /Size 5 /Root 1 0 R >>\n"
            )
            .as_bytes(),
        );
    pdf_direct_pages.extend_from_slice(
        b"<< /Root 1 0 R /Encrypt 4 0 R /ID [<0011223344556677> <0011223344556677>] >>\n",
    );
    pdf_direct_pages.extend_from_slice(format!("startxref\n{direct_xref_pos}\n%%EOF\n").as_bytes());
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_direct_pages);
    let err_direct_pages = import_pdf_to_docx(&pdf_direct_pages, &ImportOptions::default())
        .expect_err("direct /Pages dict at catalog offset must not return CleanChain");
    assert!(
        err_direct_pages.is_encrypted_document(),
        "case f direct pages got {err_direct_pages:?}"
    );

    let mut pdf_broken_xrefstm = prefix.clone();
    pdf_broken_xrefstm.extend_from_slice(format!("4 0 obj\n{encrypt_obj}\nendobj\n").as_bytes());
    let bad_stm_pos = pdf_broken_xrefstm.len();
    pdf_broken_xrefstm.extend_from_slice(
        b"5 0 obj\n<< /Type /XRef /Size 2 /W [0 0 0] /Length 0 >>\nstream\n\nendstream\nendobj\n",
    );
    let main_stm_xref = pdf_broken_xrefstm.len();
    pdf_broken_xrefstm.extend_from_slice(xref_20.as_bytes());
    pdf_broken_xrefstm.extend_from_slice(
        format!("trailer\n<< /Size 4 /Root 1 0 R /Prev {bad_stm_pos} >>\n").as_bytes(),
    );
    pdf_broken_xrefstm.extend_from_slice(
        b"<< /Root 1 0 R /Encrypt 4 0 R /ID [<0011223344556677> <0011223344556677>] >>\n",
    );
    pdf_broken_xrefstm.extend_from_slice(format!("startxref\n{main_stm_xref}\n%%EOF\n").as_bytes());
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_broken_xrefstm);
    let err_broken_stm = import_pdf_to_docx(&pdf_broken_xrefstm, &ImportOptions::default())
        .expect_err("broken /Type /XRef in /Prev must not return CleanChain");
    assert!(
        err_broken_stm.is_encrypted_document(),
        "case f broken xref stream got {err_broken_stm:?}"
    );

    // Positive check: strict 20-byte unencrypted classic PDF returns CleanChain and imports cleanly.
    let strict_clean = build_strict_20byte_pdf(&base_objects, 1, "");
    let cancel = CancellationToken::new();
    assert_eq!(
        super::super::preflight_pdf_bytes(&strict_clean, &cancel).expect("strict clean preflight"),
        super::super::XrefEncryptCheck::CleanChain {
            root_obj: 1,
            root_gen: 0
        }
    );
    assert!(import_pdf_to_docx(&strict_clean, &ImportOptions::default()).is_ok());
}

#[test]
fn rejects_r5_owner_password_colliding_with_primary_probe() {
    let encrypt_obj =
        build_r5_encrypt_dict_with_owner_password(super::super::WRONG_PASSWORD_PROBE_A.as_bytes());
    let pdf = build_shifted_xref_stream_pdf(
        b"PAD_",
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
            &encrypt_obj,
        ],
        true,
    );
    assert!(
        hayro_syntax::Pdf::new(Arc::new(pdf.clone())).is_ok(),
        "empty user password must succeed in hayro fallback"
    );
    assert!(
        hayro_syntax::Pdf::new_with_password(
            Arc::new(pdf.clone()),
            super::super::WRONG_PASSWORD_PROBE_A
        )
        .is_ok(),
        "owner password equal to primary probe must succeed on single-probe hayro"
    );
    let err = import_pdf_to_docx(&pdf, &ImportOptions::default())
        .expect_err("dual probe must still reject R5 PDF matching primary probe");
    assert!(err.is_encrypted_document(), "got {err:?}");
}

#[test]
fn rejects_invalid_encrypted_pdf_beyond_512_malformed_dicts_and_honors_cancel() {
    let mut invalid_encrypted = Vec::from(b"%PDF-1.7\n".as_slice());
    for idx in 1..=512_usize {
        invalid_encrypted
            .extend_from_slice(format!("{idx} 0 obj << <ZZ> # >> endobj\n").as_bytes());
    }
    invalid_encrypted.extend_from_slice(
            b"trailer << /Root 1 0 R /Encrypt 4 0 R /ID [<0011223344556677> <0011223344556677>] >>\n%%EOF\n",
        );
    let err = import_pdf_to_docx(&invalid_encrypted, &ImportOptions::default()).expect_err(
        "Invalid encrypted PDF after 512 broken dicts must never fall back to PdfImport",
    );
    assert!(
        err.is_encrypted_document() || matches!(err, IoError::LimitExceeded(_)),
        "expected EncryptedDocumentUnsupported or LimitExceeded, got {err:?}"
    );

    // Verify cancel check triggers even when 512 broken dicts start inside first < 16 KiB
    // and each extends ~200 KiB ahead before `# } >>`.
    let mut dense_overlap = Vec::with_capacity(512 * 16 + 220_000);
    for idx in 1..=512_usize {
        dense_overlap.extend_from_slice(format!("{idx} 0 obj << ").as_bytes());
    }
    dense_overlap.extend(std::iter::repeat_n(b' ', 200_000));
    dense_overlap.extend_from_slice(b"# } >>\n");
    let cancel = CancellationToken::new();
    cancel.cancel();
    let cancel_err = super::super::scan_fallback_trailers_for_encrypt(&dense_overlap, &cancel)
        .expect_err("cancelled scan must abort before Dict::from_bytes loops");
    assert_eq!(cancel_err, IoError::Cancelled);

    // Without cancel, dense overlapping failures still trip LimitExceeded quickly (< 1s).
    let started = std::time::Instant::now();
    let dense_err =
        super::super::scan_fallback_trailers_for_encrypt(&dense_overlap, &CancellationToken::new())
            .expect_err("dense overlapping broken dicts must hit budget limit");
    assert!(matches!(dense_err, IoError::LimitExceeded(_)));
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
}

#[test]
fn preceded_by_indirect_obj_header_requires_delimiter_beyond_32_bytes() {
    let mut non_delimited = vec![b'x'; 40];
    non_delimited.extend_from_slice(b"foobar1 0 ");
    assert!(!super::super::preceded_by_indirect_obj_header(
        &non_delimited
    ));

    let mut bracket_delimited = vec![b'x'; 40];
    bracket_delimited.extend_from_slice(b"[1 0 ");
    assert!(super::super::preceded_by_indirect_obj_header(
        &bracket_delimited
    ));
}
