use super::*;

#[test]
fn rejects_fallback_dos_bombs_within_budget() {
    let patterns: &[(&str, &[u8])] = &[
        ("unclosed_dict_lit", b"<< (\n"),
        ("obj_dict_lit", b"1 0 obj << (\n"),
        ("obj_bare_lit", b"1 0 obj (\n"),
        ("obj_array_nest", b"1 0 obj [\n"),
        ("obj_array_closed_then_lit", b"1 0 obj [ (h) (\n"),
        ("deep_comment_dict", b"<<%\n"),
        ("comment_run_dicts", b"% <<\n"),
        ("comment_lit_dicts", b"1 % << (\n"),
        ("interleaved_comment_dicts", b"<<\n1 % <<\n"),
    ];
    for (name, pattern) in patterns {
        let mut payload = Vec::from(b"%PDF-1.7\n".as_slice());
        let target = 520 * 1024;
        while payload.len() < target {
            payload.extend_from_slice(pattern);
        }
        payload.extend_from_slice(b"\n%%EOF\n");

        let started = std::time::Instant::now();
        let err = import_pdf_to_docx(&payload, &ImportOptions::default())
            .expect_err("fallback DoS bomb must be rejected");
        let elapsed = started.elapsed();
        assert!(
            matches!(err, IoError::LimitExceeded(_)),
            "{name}: expected LimitExceeded, got {err:?}"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "{name}: took too long ({elapsed:?})"
        );
    }

    // Also verify fallback-repaired Ok(pdf) containing >= 512 KiB `<< (\n` is stopped rapidly.
    let mut ok_fallback_bomb = Vec::from(
            b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >> endobj\n".as_slice(),
        );
    let target = ok_fallback_bomb.len() + 520 * 1024;
    while ok_fallback_bomb.len() < target {
        ok_fallback_bomb.extend_from_slice(b"<< (\n");
    }
    ok_fallback_bomb.extend_from_slice(b"\nstartxref\n999999\n%%EOF\n");
    let started_ok = std::time::Instant::now();
    let err_ok = import_pdf_to_docx(&ok_fallback_bomb, &ImportOptions::default())
        .expect_err("fallback-repaired DoS bomb must return LimitExceeded");
    assert!(
        matches!(err_ok, IoError::LimitExceeded(_)),
        "expected LimitExceeded, got {err_ok:?}"
    );
    assert!(
        started_ok.elapsed() < std::time::Duration::from_secs(1),
        "fallback-repaired DoS stalled: {:?}",
        started_ok.elapsed()
    );

    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert_eq!(
        super::super::guard_fallback_dos(b"%PDF-1.7\n<< (\n", &cancelled)
            .expect_err("cancelled guard_fallback_dos must return Cancelled"),
        IoError::Cancelled
    );
}

#[test]
fn rejects_fallback_dos_comment_array_and_objstm_bypasses() {
    let assert_bomb_rejected = |name: &str, payload: &[u8]| {
        assert!(
            payload.len() >= 512 * 1024,
            "{name}: payload must be >= 512 KiB (got {})",
            payload.len()
        );
        let started = std::time::Instant::now();
        let err = import_pdf_to_docx(payload, &ImportOptions::default())
            .expect_err("fallback DoS bomb must be rejected");
        let elapsed = started.elapsed();
        assert!(
            matches!(err, IoError::LimitExceeded(_)),
            "{name}: expected LimitExceeded, got {err:?}"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "{name}: took too long ({elapsed:?})"
        );
    };

    let make_repeated = |prefix: &[u8], pattern: &[u8]| -> Vec<u8> {
        let mut payload = Vec::from(prefix);
        let target = 520 * 1024;
        while payload.len() < target {
            payload.extend_from_slice(pattern);
        }
        payload.extend_from_slice(b"\n%%EOF\n");
        payload
    };

    let padded_objstm = format!(
        "<< /Type /ObjSt#6D /Length 999999 >> % {}\nstream\n",
        "x".repeat(160)
    );
    let repeated_cases: Vec<(&str, &[u8], &[u8])> = vec![
        ("comment_split_obj_num", b"%PDF-1.7\n", b"1 % x\n 0 obj (\n"),
        ("comment_split_obj_gen", b"%PDF-1.7\n", b"1 0 % x\n obj (\n"),
        (
            "comment_split_obj_digits",
            b"%PDF-1.7\n",
            b"1 % 99\n 0 % 88\n obj (\n",
        ),
        (
            "comment_split_obj_to_array",
            b"%PDF-1.7\n",
            b"1 0 obj % x\n[\n",
        ),
        (
            "comment_split_obj_to_dict_lit",
            b"%PDF-1.7\n",
            b"1 0 obj % x\n<< (\n",
        ),
        (
            "lit_wrapped_comment_split_obj_num",
            b"%PDF-1.7\n(\n",
            b"1 % x\n 0 obj (\n",
        ),
        (
            "lit_wrapped_comment_split_obj_gen",
            b"%PDF-1.7\n(\n",
            b"1 0 % x\n obj (\n",
        ),
        (
            "lit_wrapped_comment_to_array",
            b"%PDF-1.7\n(\n",
            b"1 0 obj % x\n[\n",
        ),
        (
            "objstm_comment_gap",
            b"%PDF-1.7\n",
            b"<< /Type /ObjStm /Length 999999 >> % x\nstream\n",
        ),
        (
            "objstm_hex_escape_upper",
            b"%PDF-1.7\n",
            b"<< /Type /ObjSt#6D /Length 999999 >> stream\n",
        ),
        (
            "objstm_hex_escape_lower_comment",
            b"%PDF-1.7\n",
            b"<< /Type /ObjSt#6d /Length 999999 >> % x\nstream\n",
        ),
        (
            "objstm_padded_budget",
            b"%PDF-1.7\n",
            padded_objstm.as_bytes(),
        ),
        (
            "objstm_inside_unclosed_obj_array",
            b"%PDF-1.7\n1 0 obj [\n",
            b"<< /Type /ObjSt#6D /Length 999999 >> % x\nstream\n",
        ),
        (
            "objstm_inside_unclosed_literal",
            b"%PDF-1.7\n(\n",
            b"<< /Type /ObjSt#6D /Length 999999 >> % x\nstream\n",
        ),
    ];
    for (name, prefix, pattern) in repeated_cases {
        let payload = make_repeated(prefix, pattern);
        assert_bomb_rejected(name, &payload);
    }

    // Balanced `1 0 obj [ ... ]` nesting (depth 511 <= MAX_HAYRO_OBJECT_NESTING).
    let build_balanced_obj_array = |prefix: &[u8], open: &str| -> Vec<u8> {
        let mut payload = Vec::from(prefix);
        for _ in 0..511 {
            payload.extend_from_slice(open.as_bytes());
        }
        for _ in 0..260_000 {
            payload.extend_from_slice(b"1 ");
        }
        for _ in 0..511 {
            payload.extend_from_slice(b" ]");
        }
        payload.extend_from_slice(b"\n%%EOF\n");
        payload
    };
    assert_bomb_rejected(
        "balanced_nested_obj_array_511",
        &build_balanced_obj_array(b"%PDF-1.7\n", "1 0 obj [ "),
    );
    assert_bomb_rejected(
        "balanced_nested_comment_obj_array_511",
        &build_balanced_obj_array(b"%PDF-1.7\n", "1 0 obj % x\n[ "),
    );
    assert_bomb_rejected(
        "lit_wrapped_balanced_nested_obj_array_511",
        &build_balanced_obj_array(b"%PDF-1.7\n(\n", "1 0 obj [ "),
    );

    // Top-level `% 1 0 obj` run preceding a large closed `<< ... >>` dictionary.
    let mut comment_obj_before_dict = Vec::from(b"%PDF-1.7\n".as_slice());
    for _ in 0..5_000 {
        comment_obj_before_dict.extend_from_slice(b"% 1 0 obj\n");
    }
    comment_obj_before_dict.extend_from_slice(b"<< ");
    comment_obj_before_dict.extend(std::iter::repeat_n(b' ', 520_000));
    comment_obj_before_dict.extend_from_slice(b" >>\n%%EOF\n");
    assert_bomb_rejected("comment_obj_before_large_dict", &comment_obj_before_dict);
}

#[test]
fn allows_disjoint_literal_dict_markers_and_comment_split_valid_pdf() {
    // Disjoint balanced `( << )` sequences must drain when `)` returns paren_depth to 0
    // rather than accumulating across the whole file.
    let mut disjoint = Vec::from(b"%PDF-1.7\n".as_slice());
    for _ in 0..1_000 {
        disjoint.extend_from_slice(b"( << ) ");
        disjoint.extend(std::iter::repeat_n(b' ', 520));
    }
    disjoint.extend_from_slice(b"\n%%EOF\n");
    let cancel = CancellationToken::new();
    let mut guard = super::super::FallbackDosGuard::new(&disjoint, &cancel);
    let mut i = 0_usize;
    while i < disjoint.len() {
        let step = if guard.paren_depth > 0 {
            guard.step_in_literal(i).expect("step_in_literal")
        } else if guard.in_comment {
            guard.step_in_comment(i).expect("step_in_comment")
        } else {
            guard.step_normal(i).expect("step_normal")
        };
        i = i.saturating_add(step.max(1));
    }
    assert!(
        guard.in_lit_containers.is_empty(),
        "in_lit_containers must be empty after balanced literals"
    );
    assert!(
        guard.probe_bytes < 16 * 1024,
        "disjoint literal << probes leaked across literals: {}",
        guard.probe_bytes
    );

    // Valid unencrypted PDF using comment-split object headers and closed ObjStm with % comment.
    let mut pdf = Vec::from(b"%PDF-1.7\n".as_slice());
    let o1 = pdf.len();
    pdf.extend_from_slice(
        b"1 % c1\n 0 % c2\n obj % c3\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
    );
    let o2 = pdf.len();
    pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");
    let o3 = pdf.len();
    pdf.extend_from_slice(
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>\nendobj\n",
    );
    let o4 = pdf.len();
    pdf.extend_from_slice(
            b"4 0 obj\n<< /Type /ObjSt#6D /N 0 /First 0 /Length 0 >> % c4\nstream\n\nendstream\nendobj\n",
        );
    let xref_pos = pdf.len();
    pdf.extend_from_slice(
            format!(
                "xref\n0 5\n0000000000 65535 f \r\n{o1:010} 00000 n \r\n{o2:010} 00000 n \r\n{o3:010} 00000 n \r\n{o4:010} 00000 n \r\ntrailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n"
            )
            .as_bytes(),
        );
    let imported = import_pdf_to_docx(&pdf, &ImportOptions::default())
        .expect("valid PDF with comments and closed ObjStm must import cleanly");
    assert!(imported.lossy_source);
}

#[test]
fn rejects_fallback_dos_lit_comment_number_shift_and_hex_literal_bypasses() {
    let assert_bomb_rejected = |name: &str, prefix: &[u8], pattern: &[u8]| {
        let mut payload = Vec::from(prefix);
        let target = 520 * 1024;
        while payload.len() < target {
            payload.extend_from_slice(pattern);
        }
        payload.extend_from_slice(b"\n%%EOF\n");
        let started = std::time::Instant::now();
        let err = import_pdf_to_docx(&payload, &ImportOptions::default())
            .expect_err("fallback DoS bomb must be rejected");
        let elapsed = started.elapsed();
        assert!(
            matches!(err, IoError::LimitExceeded(_)),
            "{name}: expected LimitExceeded, got {err:?}"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "{name}: took too long ({elapsed:?})"
        );
    };

    let cases: &[(&str, &[u8], &[u8])] = &[
        // Finding 1: closing `)` inside `lit_comment`
        (
            "lit_comment_close_paren_nl",
            b"%PDF-1.7\n",
            b"( 1 % )\n 0 obj [\n",
        ),
        (
            "lit_comment_close_paren_cr",
            b"%PDF-1.7\n",
            b"( 1 % )\r 0 obj [\n",
        ),
        (
            "lit_comment_close_paren_pad_nl",
            b"%PDF-1.7\n",
            b"( 1 % ) pad\n 0 obj [\n",
        ),
        (
            "lit_comment_inner_parens_pad_nl",
            b"%PDF-1.7\n",
            b"( 1 % ( ) pad\n 0 obj [\n",
        ),
        (
            "lit_comment_pending_obj_close_paren",
            b"%PDF-1.7\n",
            b"( 1 0 obj % )\n [\n",
        ),
        (
            "lit_comment_nested_close_paren_pad_nl",
            b"%PDF-1.7\n",
            b"( ( 1 % ) pad\n 0 obj [\n",
        ),
        (
            "obj_lit_comment_close_paren_pad_nl",
            b"%PDF-1.7\n",
            b"1 0 obj ( 1 % ) pad\n 0 obj [\n",
        ),
        ("lit_comment_close_dict", b"%PDF-1.7\n", b"( << % )\n"),
        (
            "dict_lit_comment_close_dict",
            b"%PDF-1.7\n<< ",
            b"( << % )\n",
        ),
        // Finding 2: ObjHeaderStage decimals, trailing-minus, signs, and bare zero tokens
        ("obj_shift_decimal", b"%PDF-1.7\n", b"1 2.5 0 obj (\n"),
        ("obj_leading_dot", b"%PDF-1.7\n", b".5 0 obj (\n"),
        ("obj_trailing_minus", b"%PDF-1.7\n", b"2- 0 obj (\n"),
        ("obj_shift_trailing_minus", b"%PDF-1.7\n", b"1 2- 0 obj (\n"),
        ("obj_shift_multi_minus", b"%PDF-1.7\n", b"1 2-9- 0 obj (\n"),
        ("obj_plus_neg_zero", b"%PDF-1.7\n", b"+2 -0 0 obj (\n"),
        ("obj_shift_dot_gen", b"%PDF-1.7\n", b"1 2 .5 obj (\n"),
        ("obj_shift_neg_gen", b"%PDF-1.7\n", b"1 2 -1 obj (\n"),
        ("obj_shift_bare_minus_gen", b"%PDF-1.7\n", b"1 2 -obj (\n"),
        (
            "obj_adjacent_neg_zero",
            b"%PDF-1.7\n",
            b"1 0 obj-0 0 obj (\n",
        ),
        // Finding 3: `<hex>` inside literal containers + `<>>>` ObjStm
        (
            "lit_objstm_hex_triple_gt",
            b"%PDF-1.7\n",
            b"(\n1 0 obj << /Type /ObjStm /H <>>> stream\n",
        ),
        (
            "top_objstm_hex_triple_gt",
            b"%PDF-1.7\n",
            b"1 0 obj << /Type /ObjStm /H <>>> stream\n",
        ),
    ];

    for (name, prefix, pattern) in cases {
        assert_bomb_rejected(name, prefix, pattern);
    }

    // Direct guard checks: `<00>` clears `pending_objstm_dict_end`, invalid `<ZZ` preserves
    // `paren_depth`, and non-shiftable / invalid numbers (`-1`, `+`, `2.5.6`, `2-9.5`) do not shift.
    let cancel = CancellationToken::new();
    fn run_guard<'a>(
        input: &'a [u8],
        cancel: &'a CancellationToken,
    ) -> super::super::FallbackDosGuard<'a> {
        let mut guard = super::super::FallbackDosGuard::new(input, cancel);
        let mut i = 0_usize;
        while i < input.len() {
            let step = if guard.paren_depth > 0 {
                guard.step_in_literal(i).expect("step_in_literal")
            } else if guard.in_comment {
                guard.step_in_comment(i).expect("step_in_comment")
            } else {
                guard.step_normal(i).expect("step_normal")
            };
            i = i.saturating_add(step.max(1));
        }
        guard
    }

    for non_objstm_stream in [
        b"1 0 obj << /Type /ObjStm >> <00> stream".as_slice(),
        b"1 0 obj [ << /Type /ObjStm >> <00> stream ]".as_slice(),
        b"(\n1 0 obj [ << /Type /ObjStm >> <00> stream ]\n)".as_slice(),
    ] {
        let guard = run_guard(non_objstm_stream, &cancel);
        assert!(
            guard.pending_objstm_dict_end.is_none(),
            "stale pending_objstm_dict_end on {:?}",
            String::from_utf8_lossy(non_objstm_stream)
        );
        assert!(
            guard.active_objstm_starts.is_empty(),
            "false active_objstm_starts on {:?}",
            String::from_utf8_lossy(non_objstm_stream)
        );
    }

    let bad_hex_in_lit = run_guard(b"(\n1 0 obj << /Type /ObjStm /H <ZZ>> stream\n)", &cancel);
    assert_eq!(bad_hex_in_lit.paren_depth, 0);
    assert!(bad_hex_in_lit.in_lit_containers.is_empty());
    assert!(bad_hex_in_lit.active_objstm_starts.is_empty());

    for non_trigger in [
        b"1 -1 0 obj (".as_slice(),
        b"1 + 0 obj (".as_slice(),
        b"1 2.5.6 0 obj (".as_slice(),
        b"1 2-9.5 0 obj (".as_slice(),
    ] {
        let guard = run_guard(non_trigger, &cancel);
        assert!(
            guard.lit_triggers.is_empty(),
            "unexpected lit_trigger on {:?}",
            String::from_utf8_lossy(non_trigger)
        );
    }

    // Single-line valid PDF objects with `%` inside string literals must not leak `in_comment`.
    let single_line_literals = b"1 0 obj (50% off) endobj ".repeat(9_000);
    let single_line_guard = run_guard(&single_line_literals, &cancel);
    assert!(!single_line_guard.in_comment);
    assert_eq!(single_line_guard.comment_lit_triggers, 0);
    super::super::guard_fallback_dos(&single_line_literals, &cancel)
        .expect("9000 single-line literal strings with % must pass guard");

    // Valid PDF (including forced fallback repair) with `%` inside string literals and ObjStm hex attr.
    let mut valid_pdf = Vec::from(b"%PDF-1.7\n".as_slice());
    let o1 = valid_pdf.len();
    valid_pdf.extend_from_slice(
        b"1 0 obj\n<< /Title (50% off / 1 % ) /Type /Catalog /Pages 2 0 R >>\nendobj\n",
    );
    let o2 = valid_pdf.len();
    valid_pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");
    let o3 = valid_pdf.len();
    valid_pdf.extend_from_slice(
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>\nendobj\n",
    );
    let o4 = valid_pdf.len();
    valid_pdf.extend_from_slice(b"4 0 obj\n(50% off)\nendobj\n");
    let o5 = valid_pdf.len();
    valid_pdf.extend_from_slice(
            b"5 0 obj\n<< /Type /ObjStm /H <00> /N 0 /First 0 /Length 0 >>\nstream\n\nendstream\nendobj\n",
        );
    let xref_pos = valid_pdf.len();
    let mut fallback_valid_pdf = valid_pdf.clone();
    fallback_valid_pdf
        .extend_from_slice(b"trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n999999\n%%EOF\n");
    valid_pdf.extend_from_slice(
            format!(
                "xref\n0 6\n0000000000 65535 f \r\n{o1:010} 00000 n \r\n{o2:010} 00000 n \r\n{o3:010} 00000 n \r\n{o4:010} 00000 n \r\n{o5:010} 00000 n \r\ntrailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n"
            )
            .as_bytes(),
        );
    for pdf_bytes in [&valid_pdf, &fallback_valid_pdf] {
        let imported = import_pdf_to_docx(pdf_bytes, &ImportOptions::default())
            .expect("valid PDF with % in string literals and hex ObjStm must import cleanly");
        assert!(imported.lossy_source);
    }
}

#[test]
fn allows_binary_streams_with_unbalanced_parens_and_non_token_dict_markers() {
    let cancel = CancellationToken::new();
    // Simulated compressed stream with unbalanced `(`, non-boundary `<<`, and closed `<< ( >>`.
    let mut payload = Vec::from(b"%PDF-1.7\n1 0 obj << /Length 400000 >>\nstream\n".as_slice());
    for k in 0..8_000 {
        payload.extend_from_slice(b"abc<<def(ghi");
        if k % 17 == 0 {
            payload.extend_from_slice(b" << (xyz) > ");
        }
        if k % 31 == 0 {
            payload.extend_from_slice(b" ( << ) ");
        }
    }
    payload.extend_from_slice(b"\nendstream\nendobj\n%%EOF\n");
    super::super::guard_fallback_dos(&payload, &cancel)
        .expect("binary stream noise must not trigger fallback literal-string false positive");
}

#[test]
fn repairs_recoverable_pdf_missing_eof_with_repair_warning() {
    let pdf_no_eof = b"%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
            2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
            3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> /Contents 4 0 R >> endobj\n\
            4 0 obj << /Length 44 >>\nstream\nBT /F1 12 Tf 72 720 Td (Repaired) Tj ET\nendstream\nendobj\n\
            trailer << /Size 5 /Root 1 0 R >>";
    let res = import_pdf_to_docx(pdf_no_eof, &ImportOptions::default())
        .expect("recoverable PDF missing %%EOF must load via repair");
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == rocx_contracts::ImportWarningKind::Repair),
        "expected Repair warning, got {:?}",
        res.warnings
    );
}

#[test]
fn allows_clean_classic_xref_pdf_with_dense_binary_stream_parens() {
    // Mirrors krilla-exported image streams: valid classic xref + clean catalog, but dense
    // unbalanced `(`, `<<`, and `%` bytes inside compressed streams that must not trip fallback DoS.
    let mut stream_body = Vec::with_capacity(600_000);
    for _ in 0..100_000 {
        stream_body.extend_from_slice(b"(\n<<% ");
    }
    let mut pdf = Vec::from(b"%PDF-1.7\n".as_slice());
    let o1 = pdf.len();
    pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
    let o2 = pdf.len();
    pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");
    let o3 = pdf.len();
    pdf.extend_from_slice(
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R >>\nendobj\n",
    );
    let o4 = pdf.len();
    pdf.extend_from_slice(
        format!("4 0 obj\n<< /Length {} >>\nstream\n", stream_body.len()).as_bytes(),
    );
    pdf.extend_from_slice(&stream_body);
    pdf.extend_from_slice(b"\nendstream\nendobj\n");
    let xref_pos = pdf.len();
    pdf.extend_from_slice(
        format!(
            "xref\n0 5\n0000000000 65535 f\r\n{o1:010} 00000 n\r\n{o2:010} 00000 n\r\n{o3:010} 00000 n\r\n{o4:010} 00000 n\r\ntrailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n"
        )
        .as_bytes(),
    );

    let imported = import_pdf_to_docx(&pdf, &ImportOptions::default())
        .expect("clean classic-xref PDF with dense stream bytes must bypass fallback DoS guard");
    assert!(imported.lossy_source);
}
