#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use crate::dict_pack::sources::SourceRecord;

/// Lexicon completeness tier based on validated unique wordform count.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LexiconTier {
    Standard,
    Core,
}

impl LexiconTier {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Core => "core",
        }
    }
}

/// Compiled single-language dictionary artifact ready for writing and bundling.
#[derive(Debug, Clone)]
pub struct CompiledLanguageDict {
    pub bcp47: String,
    pub display_name: String,
    pub native_name: String,
    pub family: String,
    pub tier: LexiconTier,
    pub word_count: usize,
    pub license: String,
    pub sources: Vec<String>,
    pub aff: String,
    pub dic: String,
}

/// Metadata identifying a compiled multi-language dictionary bundle pack.
#[derive(Debug, Clone)]
pub struct PackMeta {
    pub id: String,
    pub slug: String,
    pub display_name: String,
    pub license_summary: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackMemberManifest {
    pub language: String,
    pub display_name: String,
    pub native_name: String,
    pub family: String,
    pub tier: LexiconTier,
    pub word_count: usize,
    pub license: String,
    pub sources: Vec<String>,
    pub aff_file: String,
    pub dic_file: String,
    pub aff_sha256: String,
    pub dic_sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleManifest {
    pub id: String,
    pub version: u32,
    pub display_name: String,
    pub license_summary: String,
    pub language_count: usize,
    pub total_words: usize,
    pub members: Vec<PackMemberManifest>,
}

/// Writes the default Brazilian Indigenous dictionary pack into `out_dir`.
pub fn write_dictionary_repo(
    out_dir: &Path,
    compiled: &[CompiledLanguageDict],
    excluded: &[(String, usize)],
    sources: &[SourceRecord],
) -> Result<(String, usize), String> {
    let meta = PackMeta {
        id: "pack-br-indigenous".to_owned(),
        slug: "br-indigenous".to_owned(),
        display_name: "Brazilian Indigenous Languages".to_owned(),
        license_summary: "CC-BY-4.0 / CC-BY-SA-4.0 / GFDL-1.2+ / LGPL-3.0+ / MPL-2.0".to_owned(),
    };
    write_pack_to_repo(out_dir, &meta, compiled, excluded, sources)
}

/// Writes per-language files, bundle manifest, deterministic ZIP, attribution, README, and merged `sources.json`.
pub fn write_pack_to_repo(
    out_dir: &Path,
    meta: &PackMeta,
    compiled: &[CompiledLanguageDict],
    excluded: &[(String, usize)],
    sources: &[SourceRecord],
) -> Result<(String, usize), String> {
    let dicts_root = out_dir.join("dictionaries");
    let packs_root = out_dir.join("packs");
    let licenses_root = out_dir.join("licenses");
    fs::create_dir_all(&dicts_root).map_err(|e| e.to_string())?;
    fs::create_dir_all(&packs_root).map_err(|e| e.to_string())?;
    fs::create_dir_all(&licenses_root).map_err(|e| e.to_string())?;

    let members = write_per_language_files(&dicts_root, compiled)?;
    let total_words: usize = members.iter().map(|m| m.word_count).sum();
    let manifest = BundleManifest {
        id: meta.id.clone(),
        version: 1,
        display_name: format!("{} ({} languages)", meta.display_name, members.len()),
        license_summary: meta.license_summary.clone(),
        language_count: members.len(),
        total_words,
        members,
    };

    let manifest_json = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    fs::write(
        packs_root.join(format!("{}-v1.manifest.json", meta.slug)),
        format!("{manifest_json}\n"),
    )
    .map_err(|e| e.to_string())?;

    let pack_attribution_md =
        render_pack_attribution_md(&meta.display_name, compiled, excluded, sources);
    let merged_sources = merge_sources_json(out_dir, sources)?;
    let manifests = load_all_manifests(&packs_root)?;
    fs::write(
        out_dir.join("ATTRIBUTION.md"),
        render_repo_attribution_md(&manifests, &merged_sources),
    )
    .map_err(|e| e.to_string())?;
    fs::write(out_dir.join("README.md"), render_repo_readme_md(&manifests))
        .map_err(|e| e.to_string())?;

    let sources_json = serde_json::to_string_pretty(&merged_sources).map_err(|e| e.to_string())?;
    fs::write(out_dir.join("sources.json"), format!("{sources_json}\n"))
        .map_err(|e| e.to_string())?;
    write_license_summaries(&licenses_root)?;

    let zip_bytes = build_deterministic_bundle_zip(compiled, &manifest_json, &pack_attribution_md)?;
    let zip_sha = const_hex::encode(Sha256::digest(&zip_bytes));
    let zip_path = packs_root.join(format!("{}-v1.zip", meta.slug));
    fs::write(&zip_path, &zip_bytes).map_err(|e| e.to_string())?;
    Ok((zip_sha, zip_bytes.len()))
}

fn merge_sources_json(
    out_dir: &Path,
    new_sources: &[SourceRecord],
) -> Result<BTreeMap<String, SourceRecord>, String> {
    let path = out_dir.join("sources.json");
    let mut map: BTreeMap<String, SourceRecord> = if path.is_file() {
        let raw =
            fs::read_to_string(&path).map_err(|e| format!("read `{}`: {e}", path.display()))?;
        serde_json::from_str(&raw).map_err(|e| format!("parse `{}`: {e}", path.display()))?
    } else {
        BTreeMap::new()
    };
    for rec in new_sources {
        map.insert(rec.id.clone(), rec.clone());
    }
    Ok(map)
}

fn load_all_manifests(packs_root: &Path) -> Result<Vec<(String, BundleManifest)>, String> {
    let mut items = Vec::new();
    let entries = fs::read_dir(packs_root).map_err(|e| e.to_string())?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(stem) = name.strip_suffix(".manifest.json") {
            let raw = fs::read_to_string(entry.path()).map_err(|e| e.to_string())?;
            let manifest: BundleManifest = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
            items.push((stem.to_owned(), manifest));
        }
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(items)
}

fn write_per_language_files(
    dicts_root: &Path,
    compiled: &[CompiledLanguageDict],
) -> Result<Vec<PackMemberManifest>, String> {
    let mut members = Vec::with_capacity(compiled.len());
    for dict in compiled {
        let dir = dicts_root.join(&dict.bcp47);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let aff_name = format!("{}.aff", dict.bcp47);
        let dic_name = format!("{}.dic", dict.bcp47);
        fs::write(dir.join(&aff_name), dict.aff.as_bytes()).map_err(|e| e.to_string())?;
        fs::write(dir.join(&dic_name), dict.dic.as_bytes()).map_err(|e| e.to_string())?;

        let display_name = match dict.tier {
            LexiconTier::Standard => dict.display_name.clone(),
            LexiconTier::Core => format!("{} (Core Lexicon)", dict.display_name),
        };
        members.push(PackMemberManifest {
            language: dict.bcp47.clone(),
            display_name,
            native_name: dict.native_name.clone(),
            family: dict.family.clone(),
            tier: dict.tier,
            word_count: dict.word_count,
            license: dict.license.clone(),
            sources: dict.sources.clone(),
            aff_file: aff_name,
            dic_file: dic_name,
            aff_sha256: const_hex::encode(Sha256::digest(dict.aff.as_bytes())),
            dic_sha256: const_hex::encode(Sha256::digest(dict.dic.as_bytes())),
        });
    }
    Ok(members)
}

/// Builds a deterministic Deflate ZIP archive containing `manifest.json`, `ATTRIBUTION.md`, and all `.aff`/`.dic` files.
pub fn build_deterministic_bundle_zip(
    compiled: &[CompiledLanguageDict],
    manifest_json: &str,
    attribution_md: &str,
) -> Result<Vec<u8>, String> {
    let mut entries: Vec<(String, Vec<u8>)> = Vec::with_capacity(compiled.len() * 2 + 2);
    entries.push((
        "ATTRIBUTION.md".to_owned(),
        attribution_md.as_bytes().to_vec(),
    ));
    entries.push((
        "manifest.json".to_owned(),
        format!("{manifest_json}\n").into_bytes(),
    ));
    for dict in compiled {
        entries.push((format!("{}.aff", dict.bcp47), dict.aff.as_bytes().to_vec()));
        entries.push((format!("{}.dic", dict.bcp47), dict.dic.as_bytes().to_vec()));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let fixed_dt = DateTime::from_date_and_time(2026, 1, 1, 0, 0, 0)
        .map_err(|e| format!("zip datetime: {e}"))?;
    let opts = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(fixed_dt)
        .unix_permissions(0o644);

    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut buf);
        for (name, data) in entries {
            writer
                .start_file(&name, opts)
                .map_err(|e| format!("zip start `{name}`: {e}"))?;
            writer
                .write_all(&data)
                .map_err(|e| format!("zip write `{name}`: {e}"))?;
        }
        writer.finish().map_err(|e| format!("zip finish: {e}"))?;
    }
    Ok(buf.into_inner())
}

fn render_pack_attribution_md(
    pack_title: &str,
    compiled: &[CompiledLanguageDict],
    excluded: &[(String, usize)],
    sources: &[SourceRecord],
) -> String {
    let mut md = format!("# Attribution & Licenses — {pack_title}\n\n");
    md.push_str("All dictionaries in this pack are compiled exclusively from open-licensed public sources (no Non-Commercial or No-Derivatives restricted datasets).\n\n");
    md.push_str("## Included Languages\n\n");
    md.push_str("| Tag | Language | Family | Tier | Words | License | Sources |\n");
    md.push_str("|---|---|---|---|---:|---|---|\n");
    for dict in compiled {
        md.push_str(&format!(
            "| `{}` | {} | {} | {} | {} | {} | {} |\n",
            dict.bcp47,
            dict.display_name,
            dict.family,
            dict.tier.as_str(),
            dict.word_count,
            dict.license,
            dict.sources.join(", ")
        ));
    }
    if !excluded.is_empty() {
        md.push_str("\n## Deferred Languages (< 300 validated words)\n\n");
        for (tag, count) in excluded {
            md.push_str(&format!("- `{tag}`: {count} words\n"));
        }
    }
    md.push_str("\n## Upstream Sources\n\n");
    for src in sources {
        md.push_str(&format!(
            "- **{}** (`{}`): {} (SHA-256 `{}`)\n",
            src.name, src.license, src.url, src.sha256
        ));
    }
    md
}

fn render_repo_attribution_md(
    manifests: &[(String, BundleManifest)],
    sources: &BTreeMap<String, SourceRecord>,
) -> String {
    let mut md = String::from("# Attribution & Licenses\n\n");
    md.push_str("All dictionaries in this repository are compiled exclusively from open-licensed public sources (no Non-Commercial or No-Derivatives restricted datasets).\n\n");
    for (_, manifest) in manifests {
        md.push_str(&format!("## {}\n\n", manifest.display_name));
        md.push_str("| Tag | Language | Family | Tier | Words | License | Sources |\n");
        md.push_str("|---|---|---|---|---:|---|---|\n");
        for member in &manifest.members {
            md.push_str(&format!(
                "| `{}` | {} | {} | {} | {} | {} | {} |\n",
                member.language,
                member.display_name,
                member.family,
                member.tier.as_str(),
                member.word_count,
                member.license,
                member.sources.join(", ")
            ));
        }
        md.push('\n');
    }
    md.push_str("## Upstream Sources\n\n");
    for src in sources.values() {
        md.push_str(&format!(
            "- **{}** (`{}`): {} (SHA-256 `{}`)\n",
            src.name, src.license, src.url, src.sha256
        ));
    }
    md
}

fn render_repo_readme_md(manifests: &[(String, BundleManifest)]) -> String {
    let mut md = String::from("# Rocx Dictionaries\n\n");
    md.push_str("Downloadable open-licensed Hunspell dictionary packs for Rocx.\n\n");
    for (slug, manifest) in manifests {
        md.push_str(&format!(
            "## {} (`{}`)\n\n",
            manifest.display_name, manifest.id
        ));
        md.push_str(&format!(
            "- Languages: {}\n- Total validated wordforms: {}\n- Bundle archive: `packs/{slug}.zip`\n- Manifest: `packs/{slug}.manifest.json`\n\n",
            manifest.language_count, manifest.total_words
        ));
        md.push_str("### Included Dictionaries\n\n");
        for member in &manifest.members {
            md.push_str(&format!(
                "- `{}` — {} ({}, {} words)\n",
                member.language, member.display_name, member.family, member.word_count
            ));
        }
        md.push('\n');
    }
    md
}

fn write_license_summaries(licenses_root: &Path) -> Result<(), String> {
    fs::write(
        licenses_root.join("UPSTREAM-LICENSES.txt"),
        "Each upstream dataset retains its original open license as recorded in ../sources.json and ../ATTRIBUTION.md:\n\
         - Creative Commons Attribution 4.0 International (CC-BY-4.0): https://creativecommons.org/licenses/by/4.0/legalcode\n\
         - Creative Commons Attribution-ShareAlike 3.0 / 4.0 International (CC-BY-SA-3.0 / CC-BY-SA-4.0): https://creativecommons.org/licenses/by-sa/4.0/legalcode\n\
         - Mozilla Public License 2.0 (MPL-2.0): https://www.mozilla.org/en-US/MPL/2.0/\n\
         - GNU General Public License v3.0 (GPL-3.0): https://www.gnu.org/licenses/gpl-3.0.html\n\
         - GNU Lesser General Public License v3+ / GFDL v1.2+ (LGPL-3.0+ / GFDL-1.2+): https://www.gnu.org/licenses/\n",
    )
    .map_err(|e| e.to_string())
}
