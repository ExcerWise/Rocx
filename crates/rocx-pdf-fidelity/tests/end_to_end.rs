use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_contracts::ResourceLimits;
use rocx_io::{ExportContext, ExportOptions, export_document_to_pdf};
use rocx_pdf_fidelity::args::{PdfFidelityOptions, PdfTestMode};
use rocx_pdf_fidelity::baseline::PdfCaseVerdict;
use rocx_pdf_fidelity::pipeline::PdfSandboxOutcome;
use rocx_pdf_fidelity::runner::{locate_sandbox_worker, run_pdf_fidelity};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
    OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, WML_NS,
    write_zip_deterministic,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "rocx-pdf-e2e-{name}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn synthetic_docx_pdf() -> Vec<u8> {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="{OPC_CONTENT_TYPES_NS}">
  <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
  <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
</Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>
</Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
</Relationships>"#
    );
    let styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="{WML_NS}">
  <w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>
</w:styles>"#
    );
    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t>Quarterly Fidelity Report Heading</w:t></w:r></w:p>
    <w:p><w:r><w:t>First paragraph checking text preservation and visual layout.</w:t></w:r></w:p>
    <w:tbl>
      <w:tr>
        <w:tc><w:p><w:r><w:t>Region</w:t></w:r></w:p></w:tc>
        <w:tc><w:p><w:r><w:t>Revenue</w:t></w:r></w:p></w:tc>
      </w:tr>
      <w:tr>
        <w:tc><w:p><w:r><w:t>North</w:t></w:r></w:p></w:tc>
        <w:tc><w:p><w:r><w:t>1234</w:t></w:r></w:p></w:tc>
      </w:tr>
    </w:tbl>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
    ])
    .expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let (pdf_bytes, _) = export_document_to_pdf(&ctx, &ExportOptions::default()).expect("pdf");
    pdf_bytes
}

fn minimal_blank_scanned_pdf() -> Vec<u8> {
    let objs = [
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n",
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R >>\nendobj\n",
        "4 0 obj\n<< /Length 0 >>\nstream\n\nendstream\nendobj\n",
    ];
    build_pdf(&objs, "")
}

fn minimal_encrypted_pdf() -> Vec<u8> {
    let objs = [
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n",
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>\nendobj\n",
        "4 0 obj\n<< /Filter /Standard /V 1 /R 2 /O <0000000000000000000000000000000000000000000000000000000000000000> /U <0000000000000000000000000000000000000000000000000000000000000000> /P -4 >>\nendobj\n",
    ];
    build_pdf(&objs, "/Encrypt 4 0 R ")
}

fn build_pdf(objs: &[&str], extra_trailer: &str) -> Vec<u8> {
    let mut out = Vec::from(&b"%PDF-1.4\n"[..]);
    let mut offs = Vec::new();
    for o in objs {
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
            "trailer\n<< /Size {} /Root 1 0 R {extra_trailer}>>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

#[test]
fn end_to_end_fast_modes_cover_normal_scanned_encrypted_and_corrupt_pdfs() {
    let tmp = TempDir::new("fast");
    let corpus = tmp.0.join("corpus");
    let out = tmp.0.join("out");
    let baseline = tmp.0.join("pdf-baseline.json");
    fs::create_dir_all(corpus.join("AD")).unwrap();
    fs::write(corpus.join("AD/sample.pdf"), synthetic_docx_pdf()).unwrap();
    fs::write(corpus.join("AD/scanned.pdf"), minimal_blank_scanned_pdf()).unwrap();
    fs::write(corpus.join("AD/encrypted.pdf"), minimal_encrypted_pdf()).unwrap();
    fs::write(corpus.join("AD/corrupt.pdf"), b"%PDF-1.4\ngarbage").unwrap();

    let opts = PdfFidelityOptions {
        inputs: vec![corpus.clone()],
        modes: PdfTestMode::FAST.to_vec(),
        output_dir: out.clone(),
        baseline_path: baseline.clone(),
        in_process: true,
        schema_check: false,
        bundled_fonts_only: true,
        workers: 2,
        dpi: 72,
        ..PdfFidelityOptions::default()
    };
    let report = run_pdf_fidelity(&opts).expect("run pdf fidelity");
    assert_eq!(report.total_cases, 4 * PdfTestMode::FAST.len());
    assert!(out.join("report.json").is_file());
    assert!(out.join("report.tsv").is_file());
    assert!(out.join("index.html").is_file());
    assert!(out.join("results.jsonl").is_file());

    let enc_sb = report
        .cases
        .iter()
        .find(|c| c.fixture == "AD/encrypted.pdf" && c.mode == "sandbox-stress")
        .expect("encrypted sandbox case");
    assert_eq!(enc_sb.sandbox_outcome, Some(PdfSandboxOutcome::Encrypted));
    assert_eq!(enc_sb.verdict, PdfCaseVerdict::Pass);

    let enc_vis = report
        .cases
        .iter()
        .find(|c| c.fixture == "AD/encrypted.pdf" && c.mode == "visual-parity")
        .expect("encrypted visual case");
    assert_eq!(enc_vis.verdict, PdfCaseVerdict::Skipped);

    let corrupt_sb = report
        .cases
        .iter()
        .find(|c| c.fixture == "AD/corrupt.pdf" && c.mode == "sandbox-stress")
        .expect("corrupt sandbox case");
    assert_eq!(
        corrupt_sb.sandbox_outcome,
        Some(PdfSandboxOutcome::UnsupportedOrCorrupt)
    );
    assert_eq!(corrupt_sb.verdict, PdfCaseVerdict::Pass);

    let scanned = report
        .cases
        .iter()
        .find(|c| c.fixture == "AD/scanned.pdf" && c.mode == "first-import-text")
        .expect("scanned first-import");
    assert!(scanned.traits.iter().any(|t| t == "scanned_or_image_only"));
    assert_eq!(scanned.verdict, PdfCaseVerdict::Pass);

    let sample_text = report
        .cases
        .iter()
        .find(|c| c.fixture == "AD/sample.pdf" && c.mode == "first-import-text")
        .expect("sample first-import");
    assert!(sample_text.first_import_text.as_ref().unwrap().token_dice > 0.9);

    let sample_rt = report
        .cases
        .iter()
        .find(|c| c.fixture == "AD/sample.pdf" && c.mode == "text-roundtrip")
        .expect("sample roundtrip");
    assert!(sample_rt.text_roundtrip.as_ref().unwrap().exact_match);

    let sample_schema = report
        .cases
        .iter()
        .find(|c| c.fixture == "AD/sample.pdf" && c.mode == "docx-schema")
        .expect("sample docx-schema");
    assert_eq!(sample_schema.docx_invariants_ok, Some(true));

    // Verify --update-baseline and --resume flow.
    let update_opts = PdfFidelityOptions {
        update_baseline: true,
        resume: true,
        ..opts
    };
    let resumed = run_pdf_fidelity(&update_opts).expect("resume + update baseline");
    assert_eq!(resumed.total_cases, report.total_cases);
    assert!(baseline.is_file());
}

#[test]
fn sandboxed_backend_runs_when_worker_binary_exists() {
    let Ok(worker_exe) = locate_sandbox_worker() else {
        return;
    };
    let tmp = TempDir::new("sandbox");
    let pdf_path = tmp.0.join("sample.pdf");
    let out = tmp.0.join("out");
    fs::write(&pdf_path, synthetic_docx_pdf()).unwrap();

    let opts = PdfFidelityOptions {
        inputs: vec![pdf_path],
        modes: vec![
            PdfTestMode::SandboxStress,
            PdfTestMode::FirstImportText,
            PdfTestMode::TextRoundtrip,
        ],
        output_dir: out,
        worker_exe: Some(worker_exe),
        in_process: false,
        bundled_fonts_only: true,
        workers: 1,
        dpi: 72,
        ..PdfFidelityOptions::default()
    };
    let report = run_pdf_fidelity(&opts).expect("sandboxed run");
    assert_eq!(report.total_cases, 3);
    assert_eq!(report.failed, 0);
}

#[test]
fn sandboxed_multi_worker_avoids_appcontainer_slot_contention() {
    let Ok(worker_exe) = locate_sandbox_worker() else {
        return;
    };
    let tmp = TempDir::new("sandbox-multi");
    let corpus = tmp.0.join("corpus");
    let out = tmp.0.join("out");
    fs::create_dir_all(&corpus).unwrap();
    let pdf_bytes = synthetic_docx_pdf();
    for idx in 0..6 {
        fs::write(corpus.join(format!("doc-{idx}.pdf")), &pdf_bytes).unwrap();
    }

    let opts = PdfFidelityOptions {
        inputs: vec![corpus],
        modes: vec![
            PdfTestMode::SandboxStress,
            PdfTestMode::FirstImportText,
            PdfTestMode::TextRoundtrip,
        ],
        output_dir: out,
        worker_exe: Some(worker_exe),
        in_process: false,
        bundled_fonts_only: true,
        workers: 4,
        dpi: 72,
        ..PdfFidelityOptions::default()
    };
    let report = run_pdf_fidelity(&opts).expect("multi-worker sandboxed run");
    assert_eq!(report.total_cases, 18);
    assert_eq!(report.failed, 0);
    assert!(
        report
            .cases
            .iter()
            .all(|c| c.sandbox_outcome != Some(PdfSandboxOutcome::CrashOrError))
    );
}
