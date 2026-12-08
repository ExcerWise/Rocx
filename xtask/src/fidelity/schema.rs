use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use zip::CompressionMethod;
use zip::ZipArchive;

use super::engines::run_with_timeout;

/// Single schema validation error emitted by `OoxmlValidator` or ODF checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaErrorEntry {
    pub id: String,
    pub part: String,
    pub path: String,
    pub description: String,
}

#[derive(Debug, Deserialize)]
struct ValidatorJsonReport {
    #[allow(dead_code)]
    valid: bool,
    error_count: usize,
    errors: Vec<SchemaErrorEntry>,
}

/// Summary of schema validation comparing original vs roundtripped output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SchemaCheckResult {
    pub available: bool,
    pub note: Option<String>,
    pub original_errors: usize,
    pub roundtrip_errors: usize,
    pub new_errors: usize,
    pub sample_new_errors: Vec<SchemaErrorEntry>,
}

static VALIDATOR_DLL: OnceLock<Result<PathBuf, String>> = OnceLock::new();

/// Ensures `tools/ooxml-validator` is built and returns the path to `OoxmlValidator.dll`.
pub fn ensure_ooxml_validator() -> Result<PathBuf, String> {
    VALIDATOR_DLL
        .get_or_init(|| {
            let csproj = PathBuf::from("tools/ooxml-validator/OoxmlValidator.csproj");
            if !csproj.is_file() {
                return Err("tools/ooxml-validator/OoxmlValidator.csproj not found".to_owned());
            }

            let dll = find_built_validator_dll();
            if let Some(path) = dll {
                return Ok(path);
            }

            let mut cmd = Command::new("dotnet");
            cmd.arg("build")
                .arg(&csproj)
                .arg("-c")
                .arg("Release")
                .arg("--nologo");
            let out = run_with_timeout(&mut cmd, Duration::from_secs(120))
                .map_err(|err| format!("dotnet build OoxmlValidator failed: {err}"))?;
            if out.exit_code != 0 {
                return Err(format!(
                    "dotnet build OoxmlValidator exited {}: {}",
                    out.exit_code,
                    out.stderr.trim()
                ));
            }

            find_built_validator_dll().ok_or_else(|| {
                "OoxmlValidator.dll not found under tools/ooxml-validator/bin/Release".to_owned()
            })
        })
        .clone()
}

fn find_built_validator_dll() -> Option<PathBuf> {
    let base = Path::new("tools/ooxml-validator/bin/Release");
    if !base.is_dir() {
        return None;
    }
    let entries = fs::read_dir(base).ok()?;
    for entry in entries.flatten() {
        let candidate = entry.path().join("OoxmlValidator.dll");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Validates original vs roundtripped documents for `.docx` or `.odt`.
pub fn validate_schema_pair(
    ext: &str,
    original: &Path,
    roundtrip: &Path,
    timeout: Duration,
) -> SchemaCheckResult {
    match ext {
        "docx" => validate_docx_pair(original, roundtrip, timeout),
        "odt" => validate_odt_pair(original, roundtrip),
        other => SchemaCheckResult {
            available: false,
            note: Some(format!("no schema validator for .{other}")),
            ..SchemaCheckResult::default()
        },
    }
}

fn validate_docx_pair(original: &Path, roundtrip: &Path, timeout: Duration) -> SchemaCheckResult {
    let dll = match ensure_ooxml_validator() {
        Ok(path) => path,
        Err(reason) => {
            return SchemaCheckResult {
                available: false,
                note: Some(reason),
                ..SchemaCheckResult::default()
            };
        }
    };

    let orig_rep = match run_ooxml_validator(&dll, original, timeout) {
        Ok(rep) => rep,
        Err(err) => {
            return SchemaCheckResult {
                available: true,
                note: Some(format!("original validation failed: {err}")),
                ..SchemaCheckResult::default()
            };
        }
    };
    let rt_rep = match run_ooxml_validator(&dll, roundtrip, timeout) {
        Ok(rep) => rep,
        Err(err) => {
            return SchemaCheckResult {
                available: true,
                note: Some(format!("roundtrip validation failed: {err}")),
                original_errors: orig_rep.error_count,
                roundtrip_errors: 1,
                new_errors: 1,
                sample_new_errors: vec![SchemaErrorEntry {
                    id: "ValidatorFailure".to_owned(),
                    part: String::new(),
                    path: String::new(),
                    description: err,
                }],
            };
        }
    };

    let (new_errors, sample_new_errors) = diff_schema_errors(&orig_rep.errors, &rt_rep.errors);
    let adjusted_new = if rt_rep.error_count > orig_rep.error_count {
        new_errors.max(rt_rep.error_count - orig_rep.error_count)
    } else {
        new_errors
    };

    SchemaCheckResult {
        available: true,
        note: None,
        original_errors: orig_rep.error_count,
        roundtrip_errors: rt_rep.error_count,
        new_errors: adjusted_new,
        sample_new_errors,
    }
}

fn run_ooxml_validator(
    dll: &Path,
    docx: &Path,
    timeout: Duration,
) -> Result<ValidatorJsonReport, String> {
    let mut cmd = Command::new("dotnet");
    cmd.arg(dll).arg(docx);
    let out = run_with_timeout(&mut cmd, timeout)
        .map_err(|err| format!("OoxmlValidator execution failed: {err}"))?;
    if out.exit_code != 0 {
        return Err(format!(
            "OoxmlValidator exited {}: {}",
            out.exit_code,
            out.stderr.trim()
        ));
    }
    serde_json::from_str::<ValidatorJsonReport>(out.stdout.trim())
        .map_err(|err| format!("invalid OoxmlValidator JSON: {err}"))
}

fn normalize_schema_rule_id(id: &str) -> &str {
    match id {
        "Sch_UnexpectedElementContentExpectingComplex"
        | "Sch_InvalidElementContentExpectingComplex" => "Sch_ElementContent",
        other => other,
    }
}

/// Computes newly introduced schema errors using `(normalized_id, part, path)` multiset subtraction.
pub fn diff_schema_errors(
    original: &[SchemaErrorEntry],
    roundtrip: &[SchemaErrorEntry],
) -> (usize, Vec<SchemaErrorEntry>) {
    let mut orig_counts: BTreeMap<(&str, &str, &str), usize> = BTreeMap::new();
    for item in original {
        *orig_counts
            .entry((
                normalize_schema_rule_id(&item.id),
                item.part.as_str(),
                item.path.as_str(),
            ))
            .or_insert(0) += 1;
    }

    let mut new_count = 0usize;
    let mut samples = Vec::new();
    for item in roundtrip {
        let key = (
            normalize_schema_rule_id(&item.id),
            item.part.as_str(),
            item.path.as_str(),
        );
        if let Some(count) = orig_counts.get_mut(&key)
            && *count > 0
        {
            *count -= 1;
            continue;
        }
        new_count += 1;
        if samples.len() < 25 {
            samples.push(item.clone());
        }
    }

    (new_count, samples)
}

fn validate_odt_pair(original: &Path, roundtrip: &Path) -> SchemaCheckResult {
    let orig_errs = validate_odt_container(original);
    let rt_errs = validate_odt_container(roundtrip);
    let (new_errors, sample_new_errors) = diff_schema_errors(&orig_errs, &rt_errs);
    SchemaCheckResult {
        available: true,
        note: Some("ODF container + XML well-formedness check".to_owned()),
        original_errors: orig_errs.len(),
        roundtrip_errors: rt_errs.len(),
        new_errors,
        sample_new_errors,
    }
}

/// Validates basic ODF package rules (`mimetype` first & stored uncompressed, core XML well-formed).
pub fn validate_odt_container(path: &Path) -> Vec<SchemaErrorEntry> {
    let Ok(bytes) = fs::read(path) else {
        return vec![SchemaErrorEntry {
            id: "OdfReadFailed".to_owned(),
            part: path.display().to_string(),
            path: String::new(),
            description: "failed to read ODT bytes".to_owned(),
        }];
    };
    validate_odt_bytes(&bytes)
}

/// Validates basic ODF package invariants directly from bytes.
pub fn validate_odt_bytes(bytes: &[u8]) -> Vec<SchemaErrorEntry> {
    let cursor = std::io::Cursor::new(bytes);
    let mut archive = match ZipArchive::new(cursor) {
        Ok(zip) => zip,
        Err(err) => {
            return vec![SchemaErrorEntry {
                id: "OdfInvalidZip".to_owned(),
                part: String::new(),
                path: String::new(),
                description: format!("invalid ZIP archive: {err}"),
            }];
        }
    };

    let mut errors = Vec::new();
    check_odt_mimetype(&mut archive, &mut errors);

    for xml_part in [
        "content.xml",
        "styles.xml",
        "meta.xml",
        "META-INF/manifest.xml",
    ] {
        check_xml_entry(&mut archive, xml_part, xml_part == "content.xml" || xml_part == "META-INF/manifest.xml", &mut errors);
    }

    errors
}

fn check_odt_mimetype(
    archive: &mut ZipArchive<std::io::Cursor<&[u8]>>,
    errors: &mut Vec<SchemaErrorEntry>,
) {
    if archive.is_empty() {
        errors.push(SchemaErrorEntry {
            id: "OdfEmptyArchive".to_owned(),
            part: String::new(),
            path: String::new(),
            description: "ODT archive has no entries".to_owned(),
        });
        return;
    }

    match archive.by_index(0) {
        Ok(mut first) => {
            let entry_name = first
                .name()
                .map(|s| s.into_owned())
                .unwrap_or_else(|_| "<invalid-name>".to_owned());
            if entry_name != "mimetype" {
                errors.push(SchemaErrorEntry {
                    id: "OdfMimetypeNotFirst".to_owned(),
                    part: entry_name.clone(),
                    path: String::new(),
                    description: format!("first zip entry must be `mimetype`, got `{entry_name}`"),
                });
            }
            if first.compression() != CompressionMethod::Stored {
                errors.push(SchemaErrorEntry {
                    id: "OdfMimetypeCompressed".to_owned(),
                    part: "mimetype".to_owned(),
                    path: String::new(),
                    description: "ODT `mimetype` entry must use Stored (uncompressed) method".to_owned(),
                });
            }
            let mut content = String::new();
            let _ = first.read_to_string(&mut content);
            if content.trim() != "application/vnd.oasis.opendocument.text" {
                errors.push(SchemaErrorEntry {
                    id: "OdfMimetypeValue".to_owned(),
                    part: "mimetype".to_owned(),
                    path: String::new(),
                    description: format!("unexpected ODT mimetype `{}`", content.trim()),
                });
            }
        }
        Err(err) => errors.push(SchemaErrorEntry {
            id: "OdfMimetypeUnreadable".to_owned(),
            part: "mimetype".to_owned(),
            path: String::new(),
            description: format!("failed reading entry 0: {err}"),
        }),
    }
}

fn check_xml_entry(
    archive: &mut ZipArchive<std::io::Cursor<&[u8]>>,
    name: &str,
    required: bool,
    errors: &mut Vec<SchemaErrorEntry>,
) {
    let mut entry = match archive.by_name(name) {
        Ok(e) => e,
        Err(_) => {
            if required {
                errors.push(SchemaErrorEntry {
                    id: "OdfMissingPart".to_owned(),
                    part: name.to_owned(),
                    path: String::new(),
                    description: format!("missing required ODT part `{name}`"),
                });
            }
            return;
        }
    };

    let mut xml_bytes = Vec::new();
    if let Err(err) = entry.read_to_end(&mut xml_bytes) {
        errors.push(SchemaErrorEntry {
            id: "OdfPartReadError".to_owned(),
            part: name.to_owned(),
            path: String::new(),
            description: format!("failed reading `{name}`: {err}"),
        });
        return;
    }

    let mut reader = Reader::from_reader(xml_bytes.as_slice());
    reader.config_mut().check_end_names = true;
    let mut depth = 0usize;
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(_)) => depth += 1,
            Ok(quick_xml::events::Event::End(_)) => depth = depth.saturating_sub(1),
            Ok(quick_xml::events::Event::Eof) => {
                if depth != 0 {
                    errors.push(SchemaErrorEntry {
                        id: "OdfMalformedXml".to_owned(),
                        part: name.to_owned(),
                        path: format!("offset:{}", reader.error_position()),
                        description: format!("unclosed XML element(s) in `{name}`"),
                    });
                }
                break;
            }
            Ok(_) => {}
            Err(err) => {
                errors.push(SchemaErrorEntry {
                    id: "OdfMalformedXml".to_owned(),
                    part: name.to_owned(),
                    path: format!("offset:{}", reader.error_position()),
                    description: format!("malformed XML in `{name}`: {err}"),
                });
                break;
            }
        }
    }
}
