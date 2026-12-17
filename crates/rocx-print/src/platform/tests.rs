use std::ffi::OsString;
use std::path::Path;

use rocx_contracts::DuplexMode;

use crate::platform::{
    WINDOWS_DUPLEX_ENV_VAR, WINDOWS_PRINT_ENV_VAR, WINDOWS_PRINT_PS_COMMAND,
    WINDOWS_PRINT_TO_PS_COMMAND, WINDOWS_PRINTER_ENV_VAR, WINDOWS_TRAY_ENV_VAR,
    macos_lpr_command_spec, macos_lpr_command_spec_with_options, macos_preview_command_spec,
    submit_pdf_in_dir_with, submit_pdf_with_options_in_dir_with, windows_print_command_spec,
    windows_print_command_spec_with_options,
};
use crate::{
    PrintError, PrintPipelineConfig, sanitize_job_title, stage_print_pdf, submit_pdf_to_os_print,
    submit_pdf_to_os_print_with_options,
};

#[test]
fn sanitizes_job_title_and_stages_pdf_file() {
    assert_eq!(sanitize_job_title("Report\0\n../evil"), "Reportevil");
    assert_eq!(sanitize_job_title("...///\0\r\n   "), "document");
    assert_eq!(sanitize_job_title(""), "document");
    assert_eq!(sanitize_job_title("Q1_Summary-2026"), "Q1_Summary-2026");

    let long_title = "A".repeat(200);
    let sanitized_long = sanitize_job_title(&long_title);
    assert!(sanitized_long.len() <= 64);
    assert!(!sanitized_long.is_empty());

    let dir = std::env::temp_dir().join(format!("rust-docx-print-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path1 = stage_print_pdf(b"%PDF-1.7\n%%EOF\n", "Quarterly Report", &dir).expect("stage");
    let path2 = stage_print_pdf(b"%PDF-1.7\n%%EOF\n", "Quarterly Report", &dir).expect("stage 2");
    assert!(path1.exists());
    assert!(path2.exists());
    assert_ne!(path1, path2);
    assert_eq!(path1.extension().and_then(|e| e.to_str()), Some("pdf"));
    assert_eq!(path2.extension().and_then(|e| e.to_str()), Some("pdf"));
    assert_eq!(
        std::fs::read(&path1).expect("read staged pdf"),
        b"%PDF-1.7\n%%EOF\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rejects_empty_pdf_submission_before_spawning_os_print() {
    assert!(matches!(
        submit_pdf_to_os_print(&[], "Empty"),
        Err(PrintError::PlatformPrint(_))
    ));
    assert!(matches!(
        submit_pdf_to_os_print_with_options(&[], "Empty", &PrintPipelineConfig::default()),
        Err(PrintError::PlatformPrint(_))
    ));
}

#[test]
fn builds_windows_and_macos_command_specs_without_interpolating_apostrophes() {
    let win_path = Path::new(r"C:\Users\O'Connor\Temp\job.pdf");
    let win_spec = windows_print_command_spec(win_path);
    assert_eq!(win_spec.program, "powershell.exe");
    assert_eq!(
        win_spec.args,
        vec![
            OsString::from("-NoProfile"),
            OsString::from("-NonInteractive"),
            OsString::from("-Command"),
            OsString::from(WINDOWS_PRINT_PS_COMMAND),
        ]
    );
    assert!(
        win_spec
            .args
            .iter()
            .all(|arg| !arg.to_string_lossy().contains("O'Connor")
                && !arg.to_string_lossy().contains("job.pdf")
                && !arg.to_string_lossy().contains('\'')
                && !arg.to_string_lossy().contains('"'))
    );
    assert_eq!(
        win_spec.env,
        vec![(WINDOWS_PRINT_ENV_VAR, win_path.as_os_str().to_owned())]
    );

    let mac_path = Path::new("/Users/O'Connor/Temp/job.pdf");
    let preview_spec = macos_preview_command_spec(mac_path);
    assert_eq!(preview_spec.program, "open");
    assert_eq!(
        preview_spec.args,
        vec![
            OsString::from("-a"),
            OsString::from("Preview"),
            mac_path.as_os_str().to_owned(),
        ]
    );
    assert!(preview_spec.env.is_empty());

    let lpr_spec = macos_lpr_command_spec(mac_path);
    assert_eq!(lpr_spec.program, "lpr");
    assert_eq!(
        lpr_spec.args,
        vec![OsString::from("--"), mac_path.as_os_str().to_owned()]
    );
    assert!(lpr_spec.env.is_empty());
}

#[test]
fn printer_validation_blocks_injection_and_builds_safe_os_specs() {
    let dir = std::env::temp_dir().join(format!(
        "rust-docx-print-options-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);

    for bad_printer in [
        "; calc.exe",
        "$(whoami)",
        "-o evil",
        "bad\nprinter",
        "bad\"quote",
    ] {
        let cfg = PrintPipelineConfig {
            printer_name: Some(bad_printer.to_owned()),
            ..PrintPipelineConfig::default()
        };
        assert!(
            matches!(
                submit_pdf_to_os_print_with_options(b"%PDF-1.7\n%%EOF\n", "Doc", &cfg),
                Err(PrintError::PlatformPrint(_))
            ),
            "expected rejection for printer_name {bad_printer:?}"
        );
        assert!(matches!(
            submit_pdf_with_options_in_dir_with(
                b"%PDF-1.7\n%%EOF\n",
                "Doc",
                &cfg,
                &dir,
                |_, _, _, _| panic!("must never reach dispatcher on invalid printer_name")
            ),
            Err(PrintError::PlatformPrint(_))
        ));
    }

    for bad_tray in ["; rm -rf /", "$(id)", "-P evil", "Tray'1"] {
        let cfg = PrintPipelineConfig {
            tray: Some(bad_tray.to_owned()),
            ..PrintPipelineConfig::default()
        };
        assert!(
            matches!(
                submit_pdf_to_os_print_with_options(b"%PDF-1.7\n%%EOF\n", "Doc", &cfg),
                Err(PrintError::PlatformPrint(_))
            ),
            "expected rejection for tray {bad_tray:?}"
        );
    }
    assert!(
        !dir.exists(),
        "validation failure must happen before staging dir creation"
    );

    let mac_path = Path::new("/tmp/rocx-job.pdf");
    let mac_spec = macos_lpr_command_spec_with_options(
        mac_path,
        Some("Office_Printer"),
        Some("Tray 2"),
        DuplexMode::LongEdge,
    );
    assert_eq!(mac_spec.program, "lpr");
    assert_eq!(
        mac_spec.args,
        vec![
            OsString::from("-P"),
            OsString::from("Office_Printer"),
            OsString::from("-o"),
            OsString::from("sides=two-sided-long-edge"),
            OsString::from("-o"),
            OsString::from("InputSlot=Tray 2"),
            OsString::from("--"),
            mac_path.as_os_str().to_owned(),
        ]
    );
    assert!(mac_spec.env.is_empty());

    let short_spec =
        macos_lpr_command_spec_with_options(mac_path, None, None, DuplexMode::ShortEdge);
    assert_eq!(
        short_spec.args,
        vec![
            OsString::from("-o"),
            OsString::from("sides=two-sided-short-edge"),
            OsString::from("--"),
            mac_path.as_os_str().to_owned(),
        ]
    );

    let win_path = Path::new(r"C:\Temp\rocx-job.pdf");
    let win_spec = windows_print_command_spec_with_options(
        win_path,
        Some("Office Printer"),
        Some("Tray 2"),
        DuplexMode::LongEdge,
    );
    assert_eq!(win_spec.program, "powershell.exe");
    assert_eq!(
        win_spec.args.last(),
        Some(&OsString::from(WINDOWS_PRINT_TO_PS_COMMAND))
    );
    assert!(win_spec.args.iter().all(|a| {
        let s = a.to_string_lossy();
        !s.contains("Office Printer") && !s.contains("rocx-job.pdf") && !s.contains("Tray 2")
    }));
    assert!(
        win_spec
            .env
            .iter()
            .any(|(k, v)| *k == WINDOWS_PRINTER_ENV_VAR && v == "Office Printer")
    );
    assert!(
        win_spec
            .env
            .iter()
            .any(|(k, v)| *k == WINDOWS_PRINT_ENV_VAR && v == win_path.as_os_str())
    );
    assert!(
        win_spec
            .env
            .iter()
            .any(|(k, v)| *k == WINDOWS_DUPLEX_ENV_VAR && v == "TwoSidedLongEdge")
    );
    assert!(
        win_spec
            .env
            .iter()
            .any(|(k, v)| *k == WINDOWS_TRAY_ENV_VAR && v == "Tray 2")
    );

    let win_default_spec = windows_print_command_spec_with_options(
        win_path,
        None,
        Some("Auto"),
        DuplexMode::ShortEdge,
    );
    assert_eq!(
        win_default_spec.args.last(),
        Some(&OsString::from(WINDOWS_PRINT_PS_COMMAND))
    );
    assert!(
        win_default_spec
            .env
            .iter()
            .any(|(k, v)| *k == WINDOWS_DUPLEX_ENV_VAR && v == "TwoSidedShortEdge")
    );
    assert!(
        win_default_spec
            .env
            .iter()
            .all(|(k, _)| *k != WINDOWS_TRAY_ENV_VAR && *k != WINDOWS_PRINTER_ENV_VAR)
    );

    // "System Default" normalizes to None while preserving tray & duplex options.
    let default_cfg = PrintPipelineConfig {
        printer_name: Some("System Default".to_owned()),
        tray: Some("Auto".to_owned()),
        duplex: DuplexMode::ShortEdge,
        ..PrintPipelineConfig::default()
    };
    let staged = submit_pdf_with_options_in_dir_with(
        b"%PDF-1.7\n%%EOF\n",
        "Normalized",
        &default_cfg,
        &dir,
        |path, printer, tray, duplex| {
            assert!(path.exists());
            assert_eq!(printer, None);
            assert_eq!(tray, Some("Auto"));
            assert_eq!(duplex, DuplexMode::ShortEdge);
            Ok(())
        },
    )
    .expect("normalized options");
    assert!(staged.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cleans_up_staged_pdf_on_dispatch_failure_and_retains_on_success() {
    let dir = std::env::temp_dir().join(format!(
        "rust-docx-print-dispatch-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);

    let err = submit_pdf_in_dir_with(b"%PDF-1.7\n%%EOF\n", "Failed Job", &dir, |path| {
        assert!(path.exists());
        Err(PrintError::PlatformPrint("simulated print failure".into()))
    })
    .expect_err("dispatch failure must propagate");
    assert!(matches!(err, PrintError::PlatformPrint(_)));
    let remaining: Vec<_> = std::fs::read_dir(&dir)
        .expect("read staging dir")
        .collect::<Result<Vec<_>, _>>()
        .expect("dir entries");
    assert!(
        remaining.is_empty(),
        "failed dispatch must clean up staged PDF, found: {remaining:?}"
    );

    let ok_path = submit_pdf_in_dir_with(b"%PDF-1.7\n%%EOF\n", "Success Job", &dir, |path| {
        assert!(path.exists());
        Ok(())
    })
    .expect("dispatch success");
    assert!(
        ok_path.exists(),
        "successful dispatch must retain staged PDF for async spooler"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
