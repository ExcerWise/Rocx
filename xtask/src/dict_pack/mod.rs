#![forbid(unsafe_code)]

//! Reproducible compiler for the downloadable Brazilian Indigenous Languages dictionary pack.

pub mod bundle;
pub mod hunspell_gen;
pub mod na_sources;
pub mod normalize;
pub mod sources;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use bundle::{CompiledLanguageDict, LexiconTier, write_dictionary_repo};
use hunspell_gen::{build_and_validate_hunspell, validate_upstream_hunspell};
use na_sources::build_na_indigenous_pack;
use normalize::collect_clean_words;
use sources::{
    CachedFetcher, LanguageSpec, SourceRecord, TARGET_LANGUAGES, fetch_incubator_article_extracts,
    fetch_incubator_headwords, fetch_libreoffice_gug, fetch_ud_tokens,
    fetch_wiktionary_category_words, load_chaco_forms, load_ids_forms, record_wikimedia_source,
};

const MIN_CORE_WORDS: usize = 300;
const MIN_STANDARD_WORDS: usize = 500;

/// Target dictionary pack selection for `cargo xtask dict-pack build`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackSelection {
    BrIndigenous,
    NaIndigenous,
    All,
}

/// CLI options for `cargo xtask dict-pack build`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictPackOptions {
    pub out_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub pack: PackSelection,
}

const HELP_TEXT: &str = "usage: cargo xtask dict-pack build [--pack <br-indigenous|na-indigenous|all>] [--out <dir>] [--cache <dir>]";

/// Parses `cargo xtask dict-pack ...` CLI arguments and executes the build command.
pub fn run_dict_pack_cli<'a, I>(mut args: I) -> Result<(), String>
where
    I: Iterator<Item = &'a str>,
{
    match args.next() {
        Some("build") => {
            let opts = parse_build_args(args)?;
            run_build(&opts)
        }
        Some("--help" | "-h") | None => {
            println!("{HELP_TEXT}");
            Ok(())
        }
        Some(other) => Err(format!(
            "unknown dict-pack subcommand `{other}`\n{HELP_TEXT}"
        )),
    }
}

/// Parses arguments for `cargo xtask dict-pack build`.
pub fn parse_build_args<'a, I>(args: I) -> Result<DictPackOptions, String>
where
    I: Iterator<Item = &'a str>,
{
    let mut out_dir = PathBuf::from(r"P:\source\Rocx-dictionaries");
    let mut cache_dir = PathBuf::from("target/dict-cache");
    let mut pack = PackSelection::All;
    let mut iter = args.peekable();
    while let Some(arg) = iter.next() {
        match arg {
            "--out" => {
                let raw = iter.next().ok_or("missing value for `--out`")?;
                out_dir = PathBuf::from(raw);
            }
            "--cache" => {
                let raw = iter.next().ok_or("missing value for `--cache`")?;
                cache_dir = PathBuf::from(raw);
            }
            "--pack" => {
                let raw = iter.next().ok_or("missing value for `--pack`")?;
                pack = match raw {
                    "br-indigenous" => PackSelection::BrIndigenous,
                    "na-indigenous" => PackSelection::NaIndigenous,
                    "all" => PackSelection::All,
                    _ => return Err(format!("unknown `--pack` value `{raw}`\n{HELP_TEXT}")),
                };
            }
            "--help" | "-h" => return Err(HELP_TEXT.to_owned()),
            other => return Err(format!("unknown dict-pack flag `{other}`\n{HELP_TEXT}")),
        }
    }
    Ok(DictPackOptions {
        out_dir,
        cache_dir,
        pack,
    })
}

/// Evaluates whether a word count passes the inclusion threshold (`>= 300`).
#[must_use]
pub fn classify_lexicon_tier(word_count: usize) -> Option<LexiconTier> {
    if word_count >= MIN_STANDARD_WORDS {
        Some(LexiconTier::Standard)
    } else if word_count >= MIN_CORE_WORDS {
        Some(LexiconTier::Core)
    } else {
        None
    }
}

fn run_build(opts: &DictPackOptions) -> Result<(), String> {
    let fetcher = CachedFetcher::new(&opts.cache_dir)?;
    if matches!(opts.pack, PackSelection::BrIndigenous | PackSelection::All) {
        build_br_indigenous(&opts.out_dir, &fetcher)?;
    }
    if matches!(opts.pack, PackSelection::NaIndigenous | PackSelection::All) {
        let res = build_na_indigenous_pack(&opts.out_dir, &fetcher, classify_lexicon_tier)?;
        print_build_summary(
            "na-indigenous-v1",
            &opts.out_dir,
            &res.compiled,
            &res.excluded,
            &res.zip_sha,
            res.zip_bytes,
        );
    }
    Ok(())
}

fn build_br_indigenous(out_dir: &Path, fetcher: &CachedFetcher) -> Result<(), String> {
    let mut records = Vec::new();
    let mut compiled = Vec::new();
    let mut excluded = Vec::new();

    compiled.push(compile_libreoffice_gug(fetcher, &mut records)?);

    let ids_targets: BTreeSet<&str> = TARGET_LANGUAGES
        .iter()
        .filter_map(|l| l.ids_lang_id)
        .collect();
    let chaco_targets: BTreeSet<&str> = TARGET_LANGUAGES
        .iter()
        .filter_map(|l| l.chaco_lang_id)
        .collect();

    let ids_map = load_ids_forms(fetcher, &ids_targets, &mut records)?;
    let chaco_map = load_chaco_forms(fetcher, &chaco_targets, &mut records)?;

    for spec in TARGET_LANGUAGES {
        match compile_target_language(spec, fetcher, &ids_map, &chaco_map, &mut records)? {
            Ok(dict) => compiled.push(dict),
            Err(count) => excluded.push((spec.bcp47.to_owned(), count)),
        }
    }

    compiled.sort_by(|a, b| a.bcp47.cmp(&b.bcp47));
    let (zip_sha, zip_bytes) = write_dictionary_repo(out_dir, &compiled, &excluded, &records)?;

    print_build_summary(
        "br-indigenous-v1",
        out_dir,
        &compiled,
        &excluded,
        &zip_sha,
        zip_bytes,
    );
    Ok(())
}

fn compile_libreoffice_gug(
    fetcher: &CachedFetcher,
    records: &mut Vec<SourceRecord>,
) -> Result<CompiledLanguageDict, String> {
    let (aff, dic) = fetch_libreoffice_gug(fetcher, records)?;
    let generated = validate_upstream_hunspell(&aff, &dic, &["ág̃a", "ñanduti"])?;
    Ok(CompiledLanguageDict {
        bcp47: "gug".to_owned(),
        display_name: "Guaraní".to_owned(),
        native_name: "Avañe'ẽ".to_owned(),
        family: "Tupi-Guaraní".to_owned(),
        tier: LexiconTier::Standard,
        word_count: generated.word_count,
        license: "GFDL-1.2+ / LGPL-3.0+ / MPL-2.0".to_owned(),
        sources: vec!["LibreOffice/dictionaries (gug)".to_owned()],
        aff: generated.aff,
        dic: generated.dic,
    })
}

fn compile_target_language(
    spec: &LanguageSpec,
    fetcher: &CachedFetcher,
    ids_map: &BTreeMap<String, Vec<String>>,
    chaco_map: &BTreeMap<String, Vec<String>>,
    records: &mut Vec<SourceRecord>,
) -> Result<Result<CompiledLanguageDict, usize>, String> {
    let mut words = BTreeSet::new();
    let mut src_labels = Vec::new();
    let mut licenses = BTreeSet::new();

    collect_ud_source(
        spec,
        fetcher,
        records,
        &mut words,
        &mut src_labels,
        &mut licenses,
    )?;
    collect_wikimedia_sources(
        spec,
        fetcher,
        records,
        &mut words,
        &mut src_labels,
        &mut licenses,
    )?;
    collect_cldf_sources(
        spec,
        ids_map,
        chaco_map,
        &mut words,
        &mut src_labels,
        &mut licenses,
    );

    let Some(tier) = classify_lexicon_tier(words.len()) else {
        return Ok(Err(words.len()));
    };

    let generated = build_and_validate_hunspell(
        &words,
        spec.policy.allow_saltillo_glottal,
        spec.sample_checks,
    )?;
    let license = licenses.into_iter().collect::<Vec<_>>().join(" / ");
    Ok(Ok(CompiledLanguageDict {
        bcp47: spec.bcp47.to_owned(),
        display_name: spec.display_name.to_owned(),
        native_name: spec.native_name.to_owned(),
        family: spec.family.to_owned(),
        tier,
        word_count: generated.word_count,
        license,
        sources: src_labels,
        aff: generated.aff,
        dic: generated.dic,
    }))
}

fn collect_ud_source(
    spec: &LanguageSpec,
    fetcher: &CachedFetcher,
    records: &mut Vec<SourceRecord>,
    words: &mut BTreeSet<String>,
    src_labels: &mut Vec<String>,
    licenses: &mut BTreeSet<String>,
) -> Result<(), String> {
    let Some((repo, commit, file)) = spec.ud_conllu else {
        return Ok(());
    };
    let tokens = fetch_ud_tokens(fetcher, repo, commit, file, records)?;
    let before = words.len();
    for tok in tokens {
        collect_clean_words(&tok, spec.policy, words);
    }
    if words.len() > before {
        src_labels.push(repo.to_owned());
        licenses.insert("CC-BY-SA-4.0".to_owned());
    }
    Ok(())
}

fn collect_wikimedia_sources(
    spec: &LanguageSpec,
    fetcher: &CachedFetcher,
    records: &mut Vec<SourceRecord>,
    words: &mut BTreeSet<String>,
    src_labels: &mut Vec<String>,
    licenses: &mut BTreeSet<String>,
) -> Result<(), String> {
    let before_en = words.len();
    for cat in spec.en_wikt_cats {
        let _ =
            fetch_wiktionary_category_words(fetcher, "en.wiktionary.org", cat, spec.policy, words)?;
    }
    if words.len() > before_en {
        src_labels.push("English Wiktionary".to_owned());
        licenses.insert("CC-BY-SA-4.0".to_owned());
        record_wikimedia_source(
            records,
            "en-wiktionary",
            "English Wiktionary (MediaWiki API)",
            "https://en.wiktionary.org/w/api.php",
            b"CC-BY-SA-4.0",
        );
    }

    let before_pt = words.len();
    for cat in spec.pt_wikt_cats {
        let _ =
            fetch_wiktionary_category_words(fetcher, "pt.wiktionary.org", cat, spec.policy, words)?;
    }
    if words.len() > before_pt {
        src_labels.push("Portuguese Wiktionary".to_owned());
        licenses.insert("CC-BY-SA-4.0".to_owned());
        record_wikimedia_source(
            records,
            "pt-wiktionary",
            "Portuguese Wiktionary (MediaWiki API)",
            "https://pt.wiktionary.org/w/api.php",
            b"CC-BY-SA-4.0",
        );
    }

    if let Some(prefix) = spec.incubator_wt_prefix {
        let before = words.len();
        let _ = fetch_incubator_headwords(fetcher, prefix, spec.policy, words)?;
        if words.len() > before {
            src_labels.push(format!("Wikimedia Incubator ({prefix})"));
            licenses.insert("CC-BY-SA-4.0".to_owned());
            record_wikimedia_source(
                records,
                "wikimedia-incubator",
                "Wikimedia Incubator (MediaWiki API)",
                "https://incubator.wikimedia.org/w/api.php",
                b"CC-BY-SA-4.0",
            );
        }
    }
    if let Some(prefix) = spec.incubator_wp_prefix {
        let before = words.len();
        let _ = fetch_incubator_article_extracts(fetcher, prefix, spec.policy, words)?;
        if words.len() > before {
            src_labels.push(format!("Wikimedia Incubator ({prefix})"));
            licenses.insert("CC-BY-SA-4.0".to_owned());
            record_wikimedia_source(
                records,
                "wikimedia-incubator",
                "Wikimedia Incubator (MediaWiki API)",
                "https://incubator.wikimedia.org/w/api.php",
                b"CC-BY-SA-4.0",
            );
        }
    }
    Ok(())
}

fn collect_cldf_sources(
    spec: &LanguageSpec,
    ids_map: &BTreeMap<String, Vec<String>>,
    chaco_map: &BTreeMap<String, Vec<String>>,
    words: &mut BTreeSet<String>,
    src_labels: &mut Vec<String>,
    licenses: &mut BTreeSet<String>,
) {
    if let Some(lang_id) = spec.ids_lang_id
        && let Some(forms) = ids_map.get(lang_id)
    {
        let before = words.len();
        for f in forms {
            collect_clean_words(f, spec.policy, words);
        }
        if words.len() > before {
            src_labels.push("Intercontinental Dictionary Series (IDS)".to_owned());
            licenses.insert("CC-BY-4.0".to_owned());
        }
    }
    if let Some(lang_id) = spec.chaco_lang_id
        && let Some(forms) = chaco_map.get(lang_id)
    {
        let before = words.len();
        for f in forms {
            collect_clean_words(f, spec.policy, words);
        }
        if words.len() > before {
            src_labels.push("Lexibank Chaco Languages".to_owned());
            licenses.insert("CC-BY-4.0".to_owned());
        }
    }
}

fn print_build_summary(
    slug: &str,
    out_dir: &Path,
    compiled: &[CompiledLanguageDict],
    excluded: &[(String, usize)],
    zip_sha: &str,
    zip_bytes: usize,
) {
    println!("dict-pack output: {}", out_dir.display());
    println!("included languages ({}):", compiled.len());
    for dict in compiled {
        println!(
            "  - {:<8} {:<30} {:<8} {:>5} words [{}]",
            dict.bcp47,
            dict.display_name,
            dict.tier.as_str(),
            dict.word_count,
            dict.license
        );
    }
    if !excluded.is_empty() {
        println!("excluded languages (< {MIN_CORE_WORDS} words):");
        for (tag, count) in excluded {
            println!("  - {tag:<8} {count} words");
        }
    }
    println!(
        "bundle: packs/{slug}.zip ({zip_bytes} bytes, {} KB, sha256={zip_sha})",
        zip_bytes.div_ceil(1024)
    );
}
