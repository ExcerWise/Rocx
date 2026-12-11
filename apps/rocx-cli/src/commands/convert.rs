//! Handler for `rocx-cli convert`.

use std::io::Write;

use rocx_api::{
    ConvertOptions, ConvertReport, ConvertRuntime, convert_file_with_registry,
};

use crate::CliRuntimeHooks;
use crate::cli::ConvertArgs;
use crate::commands::{
    build_automation_sandbox, report_api_error, write_json_line, write_output_line,
};
use crate::exit_code::ExitCode;

/// Executes `rocx-cli convert`, writing output to `out` and diagnostics to `err`.
pub fn run_convert<W: Write, E: Write>(args: &ConvertArgs, out: &mut W, err: &mut E) -> ExitCode {
    run_convert_with_hooks(args, &CliRuntimeHooks::default(), out, err)
}

/// Executes `rocx-cli convert` using caller-supplied [`CliRuntimeHooks`].
pub fn run_convert_with_hooks<W: Write, E: Write>(
    args: &ConvertArgs,
    hooks: &CliRuntimeHooks,
    out: &mut W,
    err: &mut E,
) -> ExitCode {
    let opts = build_convert_options(args);
    let mut runtime = ConvertRuntime::new(hooks.format_registry.as_ref());
    if let Some(configure) = &hooks.font_configurator {
        runtime = runtime.with_font_configurator(configure.as_ref());
    }
    let report =
        match convert_file_with_registry(&args.input, &args.output, args.from, args.to, &opts, &runtime)
        {
            Ok(report) => report,
            Err(api_err) => return report_api_error(err, "convert", &api_err),
        };

    if args.json {
        return write_json_line(out, err, &report);
    }

    let summary = format_convert_summary(&report);
    write_output_line(out, err, &summary)
}

fn build_convert_options(args: &ConvertArgs) -> ConvertOptions {
    let mut opts = ConvertOptions {
        sandbox: build_automation_sandbox(&args.sandbox),
        bundled_fonts_only: args.bundled_fonts_only,
        sandbox_tier: args.sandbox.sandbox_tier,
        skip_embedded_media: args.sandbox.skip_embedded_media,
        ..ConvertOptions::default()
    };
    if let Some(mode) = args.markup_mode {
        opts.markup_mode = mode;
    }
    if let Some(tpl_mode) = args.template_mode {
        opts.template_open_mode = tpl_mode;
    }
    if let Some(paper) = args.default_paper_size {
        opts.default_paper_size = Some(paper);
    }
    opts
}

fn format_convert_summary(report: &ConvertReport) -> String {
    let mut line = format!(
        "converted {} -> {} ({} bytes",
        report.input_format.as_str(),
        report.output_format.as_str(),
        report.bytes_written
    );
    if let Some(pages) = report.page_count {
        let unit = if pages == 1 { "page" } else { "pages" };
        line.push_str(&format!(", {pages} {unit}"));
    }
    if !report.warnings.is_empty() {
        let count = report.warnings.len();
        let unit = if count == 1 { "warning" } else { "warnings" };
        line.push_str(&format!(", {count} {unit}"));
    }
    line.push(')');
    line
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_api::{ApiConfig, ConvertFormat, ConvertReport, DocxClient, ResourceLimits};
    use rocx_store::{OoxmlPackage, PackageKind, read_zip_bounded, validate_package_invariants};

    use crate::{ExitCode, run_args_with_io};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rust_docx_cli_convert_{prefix}_{}_{}",
                std::process::id(),
                seq
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn converts_md_to_keep_standard_docx_and_enforces_confined_sandbox() {
        let temp = TempDirGuard::new("md_docx");
        let work_dir = temp.path().join("work");
        std::fs::create_dir_all(&work_dir).expect("create work dir");

        let md_in = work_dir.join("notes.md");
        let docx_out = work_dir.join("notes.docx");
        std::fs::write(&md_in, b"# Quarterly Notes\n\nBody paragraph.\n").expect("write md");

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_args_with_io(
            args(&[
                "rocx-cli",
                "convert",
                &md_in.to_string_lossy(),
                &docx_out.to_string_lossy(),
                "--automation-read-root",
                &work_dir.to_string_lossy(),
                "--automation-write-root",
                &work_dir.to_string_lossy(),
                "--json",
            ]),
            &mut out,
            &mut err,
        );
        assert_eq!(
            code,
            ExitCode::Success,
            "stderr: {}",
            String::from_utf8_lossy(&err)
        );
        assert!(err.is_empty());

        let report: ConvertReport = serde_json::from_slice(&out).expect("single JSON report");
        assert_eq!(report.input_format, ConvertFormat::Markdown);
        assert_eq!(report.output_format, ConvertFormat::Docx);
        assert!(report.bytes_written > 0);
        assert_eq!(report.page_count, None);
        assert!(docx_out.exists());

        let disk_bytes = std::fs::read(&docx_out).expect("read docx");
        let zip = read_zip_bounded(&disk_bytes, &ResourceLimits::DEFAULT).expect("zip");
        assert!(!zip.entries.iter().any(|e| {
            let low = e.key.to_ascii_lowercase();
            low.contains("version") || low.contains("customxml")
        }));
        let (pkg, _) =
            OoxmlPackage::from_bytes(&disk_bytes, &ResourceLimits::DEFAULT).expect("pkg");
        assert_eq!(pkg.package_kind(), PackageKind::Document);
        validate_package_invariants(&pkg).expect("valid invariants");

        // Non-JSON summary path on PDF export with --markup-mode all vs none.
        let mut client = DocxClient::new_blank(ApiConfig::default()).expect("blank");
        client.insert_text("Base ").expect("base");
        client.set_track_changes(true).expect("track");
        client.insert_text("Added").expect("added");
        let tracked_docx = work_dir.join("tracked.docx");
        client.save_as(&tracked_docx).expect("save tracked");

        let pdf_all = work_dir.join("all.pdf");
        let pdf_none = work_dir.join("none.pdf");
        out.clear();
        err.clear();
        let pdf_code = run_args_with_io(
            args(&[
                "rocx-cli",
                "convert",
                &tracked_docx.to_string_lossy(),
                &pdf_all.to_string_lossy(),
                "--markup-mode",
                "all",
                "--bundled-fonts-only",
            ]),
            &mut out,
            &mut err,
        );
        assert_eq!(pdf_code, ExitCode::Success);
        assert!(err.is_empty());
        assert!(String::from_utf8_lossy(&out).contains("converted docx -> pdf"));

        out.clear();
        err.clear();
        let pdf_none_code = run_args_with_io(
            args(&[
                "rocx-cli",
                "convert",
                &tracked_docx.to_string_lossy(),
                &pdf_none.to_string_lossy(),
                "--markup-mode",
                "none",
                "--bundled-fonts-only",
            ]),
            &mut out,
            &mut err,
        );
        assert_eq!(pdf_none_code, ExitCode::Success);
        let all_bytes = std::fs::read(&pdf_all).expect("read all.pdf");
        let none_bytes = std::fs::read(&pdf_none).expect("read none.pdf");
        assert!(all_bytes.starts_with(b"%PDF-1."));
        assert!(none_bytes.starts_with(b"%PDF-1."));
        assert_ne!(all_bytes, none_bytes);

        // Empty --automation-confined must block reads/writes with ExitCode::SecurityOrAuth (3).
        let blocked_out = work_dir.join("blocked.docx");
        let mut out_blocked = Vec::new();
        let mut err_blocked = Vec::new();
        let denied_code = run_args_with_io(
            args(&[
                "rocx-cli",
                "convert",
                &md_in.to_string_lossy(),
                &blocked_out.to_string_lossy(),
                "--automation-confined",
                "--json",
            ]),
            &mut out_blocked,
            &mut err_blocked,
        );
        assert_eq!(denied_code, ExitCode::SecurityOrAuth);
        assert!(out_blocked.is_empty());
        assert!(!err_blocked.is_empty());
        assert!(!blocked_out.exists());

        verify_odt_convert_roundtrip(&work_dir, &docx_out);
        verify_hwpx_convert_roundtrip(&work_dir, &docx_out);
    }

    fn verify_odt_convert_roundtrip(work_dir: &Path, docx_in: &Path) {
        let odt_out = work_dir.join("notes.odt");
        let mut out = Vec::new();
        let mut err = Vec::new();
        let to_odt_code = run_args_with_io(
            args(&[
                "rocx-cli",
                "convert",
                &docx_in.to_string_lossy(),
                &odt_out.to_string_lossy(),
                "--from",
                "docx",
                "--to",
                "odt",
            ]),
            &mut out,
            &mut err,
        );
        assert_eq!(to_odt_code, ExitCode::Success);
        assert!(err.is_empty());
        assert!(String::from_utf8_lossy(&out).contains("converted docx -> odt"));
        let odt_bytes = std::fs::read(&odt_out).expect("read notes.odt");
        assert!(rocx_io::odt::package::sniff_odt_zip_magic(&odt_bytes));

        let docx_rt = work_dir.join("roundtrip_odt.docx");
        out.clear();
        err.clear();
        let to_docx_code = run_args_with_io(
            args(&[
                "rocx-cli",
                "convert",
                &odt_out.to_string_lossy(),
                &docx_rt.to_string_lossy(),
                "--from",
                "odt",
                "--to",
                "docx",
                "--json",
            ]),
            &mut out,
            &mut err,
        );
        assert_eq!(to_docx_code, ExitCode::Success);
        assert!(err.is_empty());
        let rep: ConvertReport = serde_json::from_slice(&out).expect("odt->docx JSON report");
        assert_eq!(rep.input_format, ConvertFormat::Odt);
        assert_eq!(rep.output_format, ConvertFormat::Docx);
        assert!(rep.bytes_written > 0);
    }

    fn verify_hwpx_convert_roundtrip(work_dir: &Path, docx_in: &Path) {
        let hwpx_out = work_dir.join("notes.hwpx");
        let mut out = Vec::new();
        let mut err = Vec::new();
        let to_hwpx_code = run_args_with_io(
            args(&[
                "rocx-cli",
                "convert",
                &docx_in.to_string_lossy(),
                &hwpx_out.to_string_lossy(),
                "--from",
                "docx",
                "--to",
                "hwpx",
            ]),
            &mut out,
            &mut err,
        );
        assert_eq!(to_hwpx_code, ExitCode::Success);
        assert!(err.is_empty());
        assert!(String::from_utf8_lossy(&out).contains("converted docx -> hwpx"));
        let hwpx_bytes = std::fs::read(&hwpx_out).expect("read notes.hwpx");
        assert!(rocx_io::hwpx::package::sniff_hwpx_zip_magic(&hwpx_bytes));

        let docx_rt = work_dir.join("roundtrip_hwpx.docx");
        out.clear();
        err.clear();
        let to_docx_code = run_args_with_io(
            args(&[
                "rocx-cli",
                "convert",
                &hwpx_out.to_string_lossy(),
                &docx_rt.to_string_lossy(),
                "--from",
                "hwpx",
                "--to",
                "docx",
                "--json",
            ]),
            &mut out,
            &mut err,
        );
        assert_eq!(to_docx_code, ExitCode::Success);
        assert!(err.is_empty());
        let rep: ConvertReport = serde_json::from_slice(&out).expect("hwpx->docx JSON report");
        assert_eq!(rep.input_format, ConvertFormat::Hwpx);
        assert_eq!(rep.output_format, ConvertFormat::Docx);
        assert!(rep.bytes_written > 0);
    }

    #[test]
    fn converts_rtf_txt_html_and_epub_end_to_end() {
        let temp = TempDirGuard::new("m20_cli_convert");
        let work_dir = temp.path().join("work");
        std::fs::create_dir_all(&work_dir).expect("create work dir");

        let mut client = DocxClient::new_blank(ApiConfig::default()).expect("blank");
        client.insert_text("CLI M20 Interop Test").expect("insert");
        let src_docx = work_dir.join("src.docx");
        client.save_as(&src_docx).expect("save src.docx");

        for (flag, ext, expected_fmt) in [
            ("rtf", "rtf", ConvertFormat::Rtf),
            ("txt", "txt", ConvertFormat::PlainText),
            ("html", "html", ConvertFormat::Html),
            ("epub", "epub", ConvertFormat::Epub),
        ] {
            let out_file = work_dir.join(format!("out.{ext}"));
            let mut out = Vec::new();
            let mut err = Vec::new();
            let code = run_args_with_io(
                args(&[
                    "rocx-cli",
                    "convert",
                    &src_docx.to_string_lossy(),
                    &out_file.to_string_lossy(),
                    "--from",
                    "docx",
                    "--to",
                    flag,
                    "--automation-read-root",
                    &work_dir.to_string_lossy(),
                    "--automation-write-root",
                    &work_dir.to_string_lossy(),
                    "--json",
                ]),
                &mut out,
                &mut err,
            );
            assert_eq!(
                code,
                ExitCode::Success,
                "stderr for {flag}: {}",
                String::from_utf8_lossy(&err)
            );
            let rep: ConvertReport = serde_json::from_slice(&out).expect("JSON report");
            assert_eq!(rep.input_format, ConvertFormat::Docx);
            assert_eq!(rep.output_format, expected_fmt);
            assert!(rep.bytes_written > 0);
            assert!(out_file.exists());
        }
    }
}
