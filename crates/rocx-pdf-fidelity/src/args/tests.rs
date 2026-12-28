use rocx_fidelity_core::engines::EngineKind;

use super::{PdfFidelityOptions, PdfTestMode, parse_pdf_fidelity_args};
use crate::discovery::SizeBucket;

#[test]
fn defaults_exclude_word_com_and_use_fast_modes() {
    let opts = PdfFidelityOptions::default();
    assert_eq!(opts.modes, PdfTestMode::FAST.to_vec());
    assert!(!opts.modes.contains(&PdfTestMode::DocxInterop));
    assert!(!opts.engines.contains(&EngineKind::Word));
    assert!(opts.engines.contains(&EngineKind::LibreOffice));
    assert!(opts.dedupe);
}

#[test]
fn parses_all_cli_flags_and_rejects_invalid_values() {
    let opts = parse_pdf_fidelity_args([
        "--manifest",
        "E:\\rocx-data\\manifest.jsonl",
        "--corpus-root",
        "E:\\rocx-data",
        "--sample",
        "25",
        "--seed",
        "s1",
        "--countries",
        "ad,BR",
        "--size-buckets",
        "xs,lg",
        "--modes",
        "all",
        "--engines",
        "libreoffice,eurooffice",
        "--workers",
        "4",
        "--dpi",
        "120",
        "--ssim-floor",
        "0.85",
        "--text-floor",
        "0.90",
        "--first-import-text-floor",
        "0.88",
        "--max-x-shift-pt",
        "12.0",
        "--max-pixel-diff-pct",
        "30.0",
        "--timeout-secs",
        "45",
        "--max-diff-images",
        "5",
        "--no-dedupe",
        "--clean-work",
        "--resume",
        "--save-all-diffs",
        "--strict-floors",
        "--update-baseline",
        "--in-process",
        "--bundled-fonts-only",
        "--no-schema-check",
        "--ignore-page-size-mismatch",
    ])
    .expect("valid args");
    assert_eq!(opts.modes.len(), PdfTestMode::ALL.len());
    assert_eq!(opts.sample, Some(25));
    assert_eq!(opts.countries.unwrap(), vec!["AD", "BR"]);
    assert_eq!(
        opts.size_buckets.unwrap(),
        vec![SizeBucket::Xs, SizeBucket::Lg]
    );
    assert!(!opts.dedupe);
    assert!(opts.in_process);
    assert!(opts.clean_work);
    assert!(opts.resume);
    assert_eq!(opts.dpi, 120);
    assert_eq!(opts.workers, 4);

    assert!(parse_pdf_fidelity_args(["--help"]).unwrap().help);
    assert!(parse_pdf_fidelity_args(["--modes", "bogus"]).is_err());
    assert!(parse_pdf_fidelity_args(["--dpi", "60"]).is_err());
    assert!(parse_pdf_fidelity_args(["--ssim-floor", "1.5"]).is_err());
    assert!(parse_pdf_fidelity_args(["--sample", "0"]).is_err());
    assert!(
        parse_pdf_fidelity_args(["--engines", "none"])
            .unwrap()
            .engines
            .is_empty()
    );
    assert!(
        parse_pdf_fidelity_args(["--engines", "auto"])
            .unwrap()
            .auto_engines
    );
    assert!(parse_pdf_fidelity_args(["--unknown-flag"]).is_err());
}
