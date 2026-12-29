//! Handler for `rocx-cli convert`.

use std::io::Write;

use rocx_api::{ConvertOptions, ConvertReport, ConvertRuntime, convert_file_with_registry};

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
    let report = match convert_file_with_registry(
        &args.input,
        &args.output,
        args.from,
        args.to,
        &opts,
        &runtime,
    ) {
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
mod tests;
