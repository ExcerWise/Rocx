#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::dict_pack::normalize::{
    CleanPolicy, collect_clean_words, extract_conllu_tokens, parse_csv_records,
    strip_wikitext_markup,
};

pub const LO_COMMIT: &str = "79195b017e6d70151337856c59e7d13d311d6630";
pub const IDS_COMMIT: &str = "bf6c9f8c7d25c15e61e338f3ed29ae46b844c0f8";
pub const CHACO_COMMIT: &str = "9363eb48e317c66225992c86a5bd6d62d740a22c";

const USER_AGENT: &str = "RocxDictBuilder/1.0 (https://github.com/ExcerWise/rocx-dictionaries)";
const MAX_FETCH_BYTES: usize = 128 * 1024 * 1024;

/// Recorded provenance metadata for an upstream source file or API snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SourceRecord {
    pub id: String,
    pub name: String,
    pub url: String,
    pub license: String,
    pub sha256: String,
    pub bytes: usize,
}

/// Specification of a Brazilian Indigenous language target compiled into the pack.
#[derive(Debug, Clone, Copy)]
pub struct LanguageSpec {
    pub bcp47: &'static str,
    pub display_name: &'static str,
    pub native_name: &'static str,
    pub family: &'static str,
    pub policy: CleanPolicy,
    pub sample_checks: &'static [&'static str],
    pub ud_conllu: Option<(&'static str, &'static str, &'static str)>,
    pub en_wikt_cats: &'static [&'static str],
    pub pt_wikt_cats: &'static [&'static str],
    pub incubator_wt_prefix: Option<&'static str>,
    pub incubator_wp_prefix: Option<&'static str>,
    pub ids_lang_id: Option<&'static str>,
    pub chaco_lang_id: Option<&'static str>,
}

const DEFAULT_POLICY: CleanPolicy = CleanPolicy {
    allow_ascii_latin: true,
    allow_barred_vowels: true,
    allow_saltillo_glottal: false,
    allow_initial_apostrophe: true,
    allow_extended_latin: false,
    allow_medial_colon: false,
    allow_cherokee: false,
    allow_ucas: false,
};

const TUDET_GLOTTAL_POLICY: CleanPolicy = CleanPolicy {
    allow_ascii_latin: true,
    allow_barred_vowels: true,
    allow_saltillo_glottal: true,
    allow_initial_apostrophe: true,
    allow_extended_latin: false,
    allow_medial_colon: false,
    allow_cherokee: false,
    allow_ucas: false,
};

/// Target Brazilian Indigenous languages evaluated for inclusion (`>= 300` words gate).
pub const TARGET_LANGUAGES: &[LanguageSpec] = &[
    LanguageSpec {
        bcp47: "yrl-BR",
        display_name: "Nheengatu",
        native_name: "Nheengatu",
        family: "Tupi-Guaraní",
        policy: DEFAULT_POLICY,
        sample_checks: &["nheengatu", "paraná"],
        ud_conllu: None,
        en_wikt_cats: &[
            "Category:Nheengatu lemmas",
            "Category:Nheengatu non-lemma forms",
        ],
        pt_wikt_cats: &["Categoria:!Entrada (Nheengatu)"],
        incubator_wt_prefix: Some("Wt/yrl/"),
        incubator_wp_prefix: Some("Wp/yrl/"),
        ids_lang_id: None,
        chaco_lang_id: None,
    },
    LanguageSpec {
        bcp47: "tpn-BR",
        display_name: "Tupinambá (Old Tupi)",
        native_name: "Abá-nhe'enga",
        family: "Tupi-Guaraní",
        policy: TUDET_GLOTTAL_POLICY,
        sample_checks: &["taba"],
        ud_conllu: Some((
            "UniversalDependencies/UD_Tupinamba-TuDeT",
            "38ace3e260c0222b43edbca751ad3654a0442efd",
            "tpn_tudet-ud-test.conllu",
        )),
        en_wikt_cats: &[
            "Category:Old Tupi lemmas",
            "Category:Old Tupi non-lemma forms",
        ],
        pt_wikt_cats: &["Categoria:!Entrada (Tupi)"],
        incubator_wt_prefix: None,
        incubator_wp_prefix: None,
        ids_lang_id: None,
        chaco_lang_id: None,
    },
    LanguageSpec {
        bcp47: "gun-BR",
        display_name: "Mbyá Guaraní",
        native_name: "Mbyá Ayvu",
        family: "Tupi-Guaraní",
        policy: DEFAULT_POLICY,
        sample_checks: &["ha'e", "ka'aguy"],
        ud_conllu: Some((
            "UniversalDependencies/UD_Mbya_Guarani-Thomas",
            "dba1f34ae6c2f6c69f3276add633814d98b7371e",
            "gun_thomas-ud-test.conllu",
        )),
        en_wikt_cats: &["Category:Mbya Guarani lemmas"],
        pt_wikt_cats: &[],
        incubator_wt_prefix: None,
        incubator_wp_prefix: None,
        ids_lang_id: None,
        chaco_lang_id: None,
    },
    LanguageSpec {
        bcp47: "kgp-BR",
        display_name: "Kaingang",
        native_name: "Kanhgág",
        family: "Macro-Jê",
        policy: DEFAULT_POLICY,
        sample_checks: &["kanhgág", "vẽnh"],
        ud_conllu: None,
        en_wikt_cats: &["Category:Kaingang lemmas"],
        pt_wikt_cats: &["Categoria:!Entrada (Caingangue)"],
        incubator_wt_prefix: None,
        incubator_wp_prefix: Some("Wp/kgp/"),
        ids_lang_id: None,
        chaco_lang_id: None,
    },
    LanguageSpec {
        bcp47: "gub-BR",
        display_name: "Guajajara (Tenetehára)",
        native_name: "Zeenget",
        family: "Tupi-Guaraní",
        policy: DEFAULT_POLICY,
        sample_checks: &["rehe", "pupe"],
        ud_conllu: Some((
            "UniversalDependencies/UD_Guajajara-TuDeT",
            "7c526347d648ed4d98b5e1f38904719e3759d540",
            "gub_tudet-ud-test.conllu",
        )),
        en_wikt_cats: &[],
        pt_wikt_cats: &[],
        incubator_wt_prefix: None,
        incubator_wp_prefix: None,
        ids_lang_id: None,
        chaco_lang_id: None,
    },
    LanguageSpec {
        bcp47: "myu-BR",
        display_name: "Mundurukú",
        native_name: "Wuy Jugu",
        family: "Tupian (Mundurukú)",
        policy: TUDET_GLOTTAL_POLICY,
        sample_checks: &[],
        ud_conllu: Some((
            "UniversalDependencies/UD_Munduruku-TuDeT",
            "c8f8dffacf12cdeb59f6020cbed758258b8277bb",
            "myu_tudet-ud-test.conllu",
        )),
        en_wikt_cats: &["Category:Mundurukú lemmas"],
        pt_wikt_cats: &[],
        incubator_wt_prefix: None,
        incubator_wp_prefix: None,
        ids_lang_id: None,
        chaco_lang_id: None,
    },
    LanguageSpec {
        bcp47: "apu-BR",
        display_name: "Apurinã",
        native_name: "Popũkare",
        family: "Arawakan",
        policy: DEFAULT_POLICY,
        sample_checks: &["ĩthupa"],
        ud_conllu: Some((
            "UniversalDependencies/UD_Apurina-UFPA",
            "d3439fb3ad4cfc123eaf849e67b579cce2d3e778",
            "apu_ufpa-ud-test.conllu",
        )),
        en_wikt_cats: &["Category:Apurinã lemmas"],
        pt_wikt_cats: &[],
        incubator_wt_prefix: None,
        incubator_wp_prefix: None,
        ids_lang_id: None,
        chaco_lang_id: None,
    },
    LanguageSpec {
        bcp47: "arr-BR",
        display_name: "Karo (Arara)",
        native_name: "Itogapuk",
        family: "Tupian (Ramarama)",
        policy: TUDET_GLOTTAL_POLICY,
        sample_checks: &[],
        ud_conllu: Some((
            "UniversalDependencies/UD_Karo-TuDeT",
            "7c899bfb24cf83329560d7cf1985e7f02fc9e78e",
            "arr_tudet-ud-test.conllu",
        )),
        en_wikt_cats: &[],
        pt_wikt_cats: &[],
        incubator_wt_prefix: None,
        incubator_wp_prefix: None,
        ids_lang_id: None,
        chaco_lang_id: None,
    },
    LanguageSpec {
        bcp47: "aqz-BR",
        display_name: "Akuntsú",
        native_name: "Akuntsú",
        family: "Tupian (Tuparí)",
        policy: TUDET_GLOTTAL_POLICY,
        sample_checks: &[],
        ud_conllu: Some((
            "UniversalDependencies/UD_Akuntsu-TuDeT",
            "22c44e72fa84b3021a8eb12727534c7815af1bac",
            "aqz_tudet-ud-test.conllu",
        )),
        en_wikt_cats: &[],
        pt_wikt_cats: &[],
        incubator_wt_prefix: None,
        incubator_wp_prefix: None,
        ids_lang_id: None,
        chaco_lang_id: None,
    },
    LanguageSpec {
        bcp47: "urb-BR",
        display_name: "Ka'apor",
        native_name: "Ka'apor",
        family: "Tupi-Guaraní",
        policy: DEFAULT_POLICY,
        sample_checks: &[],
        ud_conllu: Some((
            "UniversalDependencies/UD_Kaapor-TuDeT",
            "cd78ca580e6ded299961e9f2c7392f329925341e",
            "urb_tudet-ud-test.conllu",
        )),
        en_wikt_cats: &[],
        pt_wikt_cats: &[],
        incubator_wt_prefix: None,
        incubator_wp_prefix: None,
        ids_lang_id: None,
        chaco_lang_id: None,
    },
    LanguageSpec {
        bcp47: "mpu-BR",
        display_name: "Makuráp",
        native_name: "Makuráp",
        family: "Tupian (Tuparí)",
        policy: TUDET_GLOTTAL_POLICY,
        sample_checks: &[],
        ud_conllu: Some((
            "UniversalDependencies/UD_Makurap-TuDeT",
            "e77a66bfef7562de323d0bd1d71f49325a49352a",
            "mpu_tudet-ud-test.conllu",
        )),
        en_wikt_cats: &[],
        pt_wikt_cats: &[],
        incubator_wt_prefix: None,
        incubator_wp_prefix: None,
        ids_lang_id: None,
        chaco_lang_id: None,
    },
    LanguageSpec {
        bcp47: "mbc-BR",
        display_name: "Macushi",
        native_name: "Pemon (Macuxi)",
        family: "Cariban",
        policy: DEFAULT_POLICY,
        sample_checks: &["pata", "non"],
        ud_conllu: None,
        en_wikt_cats: &["Category:Macushi lemmas"],
        pt_wikt_cats: &[],
        incubator_wt_prefix: None,
        incubator_wp_prefix: None,
        ids_lang_id: Some("173"),
        chaco_lang_id: None,
    },
    LanguageSpec {
        bcp47: "waw-BR",
        display_name: "Wai Wai",
        native_name: "Waiwai",
        family: "Cariban",
        policy: DEFAULT_POLICY,
        sample_checks: &["roowo"],
        ud_conllu: None,
        en_wikt_cats: &[],
        pt_wikt_cats: &[],
        incubator_wt_prefix: None,
        incubator_wp_prefix: None,
        ids_lang_id: Some("175"),
        chaco_lang_id: None,
    },
    LanguageSpec {
        bcp47: "wau-BR",
        display_name: "Waurá",
        native_name: "Wauja",
        family: "Arawakan",
        policy: DEFAULT_POLICY,
        sample_checks: &[],
        ud_conllu: None,
        en_wikt_cats: &[],
        pt_wikt_cats: &[],
        incubator_wt_prefix: None,
        incubator_wp_prefix: None,
        ids_lang_id: Some("267"),
        chaco_lang_id: None,
    },
    LanguageSpec {
        bcp47: "kbc-BR",
        display_name: "Kadiwéu",
        native_name: "Ejiwajegi",
        family: "Guaicuruan",
        policy: DEFAULT_POLICY,
        sample_checks: &[],
        ud_conllu: None,
        en_wikt_cats: &[],
        pt_wikt_cats: &[],
        incubator_wt_prefix: None,
        incubator_wp_prefix: None,
        ids_lang_id: None,
        chaco_lang_id: Some("Kadiweo"),
    },
];

/// Cached HTTPS fetcher with local disk cache keyed by URL SHA-256.
pub struct CachedFetcher {
    agent: ureq::Agent,
    cache_dir: PathBuf,
}

impl CachedFetcher {
    pub fn new(cache_dir: &Path) -> Result<Self, String> {
        fs::create_dir_all(cache_dir).map_err(|e| format!("create cache dir: {e}"))?;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let tls_config = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls_config)
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_per_read(Some(Duration::from_secs(30)))
            .timeout_global(Some(Duration::from_secs(120)))
            .build()
            .into();
        Ok(Self {
            agent,
            cache_dir: cache_dir.to_owned(),
        })
    }

    pub fn fetch_text(&self, url: &str) -> Result<String, String> {
        let bytes = self.fetch_bytes(url)?;
        String::from_utf8(bytes).map_err(|e| format!("UTF-8 decode `{url}`: {e}"))
    }

    pub fn fetch_bytes(&self, url: &str) -> Result<Vec<u8>, String> {
        let key = const_hex::encode(Sha256::digest(url.as_bytes()));
        let cache_path = self.cache_dir.join(format!("{key}.bin"));
        if cache_path.is_file() {
            return fs::read(&cache_path)
                .map_err(|e| format!("read cache `{}`: {e}", cache_path.display()));
        }

        std::thread::sleep(Duration::from_millis(120));
        let mut resp = match self.agent.get(url).header("User-Agent", USER_AGENT).call() {
            Ok(resp) => resp,
            Err(_) => {
                std::thread::sleep(Duration::from_secs(2));
                self.agent
                    .get(url)
                    .header("User-Agent", USER_AGENT)
                    .call()
                    .map_err(|e| format!("HTTP GET `{url}`: {e}"))?
            }
        };

        let mut out = Vec::new();
        resp.body_mut()
            .as_reader()
            .take((MAX_FETCH_BYTES + 1) as u64)
            .read_to_end(&mut out)
            .map_err(|e| format!("read body `{url}`: {e}"))?;
        if out.len() > MAX_FETCH_BYTES {
            return Err(format!("response `{url}` exceeded {MAX_FETCH_BYTES} bytes"));
        }
        fs::write(&cache_path, &out)
            .map_err(|e| format!("write cache `{}`: {e}", cache_path.display()))?;
        Ok(out)
    }
}

/// Fetches LibreOffice Guaraní (`gug`) upstream `.aff` and `.dic` files.
pub fn fetch_libreoffice_gug(
    fetcher: &CachedFetcher,
    records: &mut Vec<SourceRecord>,
) -> Result<(String, String), String> {
    let aff_url = format!(
        "https://raw.githubusercontent.com/LibreOffice/dictionaries/{LO_COMMIT}/gug/gug.aff"
    );
    let dic_url = format!(
        "https://raw.githubusercontent.com/LibreOffice/dictionaries/{LO_COMMIT}/gug/gug.dic"
    );
    let aff = fetcher.fetch_text(&aff_url)?;
    let dic = fetcher.fetch_text(&dic_url)?;
    push_record(
        records,
        "lo-gug-aff",
        "LibreOffice Guaraní (.aff)",
        &aff_url,
        "GFDL-1.2+ / LGPL-3.0+ / MPL-2.0",
        aff.as_bytes(),
    );
    push_record(
        records,
        "lo-gug-dic",
        "LibreOffice Guaraní (.dic)",
        &dic_url,
        "GFDL-1.2+ / LGPL-3.0+ / MPL-2.0",
        dic.as_bytes(),
    );
    Ok((aff, dic))
}

/// Loads `IDS` `forms.csv` indexed by `Language_ID` -> list of `Form` / `Value` strings.
pub fn load_ids_forms(
    fetcher: &CachedFetcher,
    target_ids: &BTreeSet<&str>,
    records: &mut Vec<SourceRecord>,
) -> Result<BTreeMap<String, Vec<String>>, String> {
    let url = format!(
        "https://raw.githubusercontent.com/intercontinental-dictionary-series/ids/{IDS_COMMIT}/cldf/forms.csv"
    );
    let csv_text = fetcher.fetch_text(&url)?;
    push_record(
        records,
        "ids-forms",
        "Intercontinental Dictionary Series (CLDF)",
        &url,
        "CC-BY-4.0",
        csv_text.as_bytes(),
    );
    index_cldf_forms(&csv_text, target_ids)
}

/// Loads `lexibank/chacolanguages` `forms.csv` indexed by `Language_ID`.
pub fn load_chaco_forms(
    fetcher: &CachedFetcher,
    target_ids: &BTreeSet<&str>,
    records: &mut Vec<SourceRecord>,
) -> Result<BTreeMap<String, Vec<String>>, String> {
    let url = format!(
        "https://raw.githubusercontent.com/lexibank/chacolanguages/{CHACO_COMMIT}/cldf/forms.csv"
    );
    let csv_text = fetcher.fetch_text(&url)?;
    push_record(
        records,
        "lexibank-chaco",
        "Lexibank Chaco Languages (CLDF)",
        &url,
        "CC-BY-4.0",
        csv_text.as_bytes(),
    );
    index_cldf_forms(&csv_text, target_ids)
}

pub fn index_cldf_forms(
    csv_text: &str,
    target_ids: &BTreeSet<&str>,
) -> Result<BTreeMap<String, Vec<String>>, String> {
    let rows = parse_csv_records(csv_text)?;
    let Some(header) = rows.first() else {
        return Ok(BTreeMap::new());
    };
    let lang_col = find_col(header, "Language_ID")?;
    let form_col = find_col(header, "Form")?;
    let val_col = header.iter().position(|h| h == "Value");

    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in rows.iter().skip(1) {
        let Some(lang_id) = row.get(lang_col) else {
            continue;
        };
        if !target_ids.contains(lang_id.as_str()) {
            continue;
        }
        let bucket = map.entry(lang_id.clone()).or_default();
        if let Some(form) = row.get(form_col)
            && !form.trim().is_empty()
        {
            bucket.push(form.clone());
        }
        if let Some(vc) = val_col
            && let Some(val) = row.get(vc)
            && !val.trim().is_empty()
        {
            bucket.push(val.clone());
        }
    }
    Ok(map)
}

fn find_col(header: &[String], name: &str) -> Result<usize, String> {
    header
        .iter()
        .position(|h| h == name)
        .ok_or_else(|| format!("missing CSV column `{name}`"))
}

/// Fetches a UD `.conllu` treebank file and returns extracted tokens plus source label.
pub fn fetch_ud_tokens(
    fetcher: &CachedFetcher,
    repo: &str,
    commit: &str,
    file: &str,
    records: &mut Vec<SourceRecord>,
) -> Result<Vec<String>, String> {
    let url = format!("https://raw.githubusercontent.com/{repo}/{commit}/{file}");
    let content = fetcher.fetch_text(&url)?;
    push_record(
        records,
        repo,
        repo,
        &url,
        "CC-BY-SA-4.0",
        content.as_bytes(),
    );
    Ok(extract_conllu_tokens(&content))
}

/// Records Wikimedia API provenance once per host/endpoint.
pub fn record_wikimedia_source(
    records: &mut Vec<SourceRecord>,
    id: &str,
    name: &str,
    url: &str,
    bytes: &[u8],
) {
    push_record(records, id, name, url, "CC-BY-SA-4.0", bytes);
}

/// Fetches all page titles in a Wikimedia Wiktionary category (`CC-BY-SA-4.0`).
pub fn fetch_wiktionary_category_words(
    fetcher: &CachedFetcher,
    host: &str,
    category: &str,
    policy: CleanPolicy,
    words: &mut BTreeSet<String>,
) -> Result<usize, String> {
    let mut cmcontinue: Option<String> = None;
    let mut fetched = 0usize;
    loop {
        let mut url = format!(
            "https://{host}/w/api.php?action=query&list=categorymembers&cmtitle={}&cmnamespace=0&cmlimit=500&format=json",
            percent_encode_param(category)
        );
        if let Some(token) = &cmcontinue {
            url.push_str("&cmcontinue=");
            url.push_str(&percent_encode_param(token));
        }
        let body = fetcher.fetch_text(&url)?;
        let json: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| format!("parse `{url}`: {e}"))?;
        if let Some(members) = json["query"]["categorymembers"].as_array() {
            for item in members {
                if let Some(title) = item["title"].as_str() {
                    if title.contains("/languages ") {
                        continue;
                    }
                    fetched += 1;
                    collect_clean_words(title, policy, words);
                }
            }
        }
        match json["continue"]["cmcontinue"].as_str() {
            Some(next) if !next.is_empty() => cmcontinue = Some(next.to_owned()),
            _ => break,
        }
    }
    Ok(fetched)
}

/// Fetches Wikimedia Incubator dictionary headwords under `Wt/<lang>/` (`CC-BY-SA-4.0`).
pub fn fetch_incubator_headwords(
    fetcher: &CachedFetcher,
    prefix: &str,
    policy: CleanPolicy,
    words: &mut BTreeSet<String>,
) -> Result<usize, String> {
    let mut apcontinue: Option<String> = None;
    let mut fetched = 0usize;
    loop {
        let mut url = format!(
            "https://incubator.wikimedia.org/w/api.php?action=query&list=allpages&apprefix={}&aplimit=500&format=json",
            percent_encode_param(prefix)
        );
        if let Some(token) = &apcontinue {
            url.push_str("&apcontinue=");
            url.push_str(&percent_encode_param(token));
        }
        let body = fetcher.fetch_text(&url)?;
        let json: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| format!("parse `{url}`: {e}"))?;
        if let Some(pages) = json["query"]["allpages"].as_array() {
            for item in pages {
                if let Some(title) = item["title"].as_str()
                    && let Some(headword) = title.strip_prefix(prefix)
                {
                    if headword.contains(':') || headword.contains('/') {
                        continue;
                    }
                    fetched += 1;
                    collect_clean_words(headword, policy, words);
                }
            }
        }
        match json["continue"]["apcontinue"].as_str() {
            Some(next) if !next.is_empty() => apcontinue = Some(next.to_owned()),
            _ => break,
        }
    }
    Ok(fetched)
}

/// Fetches Wikimedia Incubator Wikipedia wikitext under `Wp/<lang>/` (`CC-BY-SA-4.0`) in batches of 50.
pub fn fetch_incubator_article_extracts(
    fetcher: &CachedFetcher,
    prefix: &str,
    policy: CleanPolicy,
    words: &mut BTreeSet<String>,
) -> Result<usize, String> {
    let mut gapcontinue: Option<String> = None;
    let mut pages_read = 0usize;
    loop {
        let mut url = format!(
            "https://incubator.wikimedia.org/w/api.php?action=query&generator=allpages&gapprefix={}&gaplimit=50&prop=revisions&rvprop=content&rvslots=main&format=json",
            percent_encode_param(prefix)
        );
        if let Some(token) = &gapcontinue {
            url.push_str("&gapcontinue=");
            url.push_str(&percent_encode_param(token));
        }
        let body = fetcher.fetch_text(&url)?;
        let json: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| format!("parse `{url}`: {e}"))?;
        if let Some(pages) = json["query"]["pages"].as_object() {
            for page in pages.values() {
                if let Some(title) = page["title"].as_str()
                    && let Some(stripped) = title.strip_prefix(prefix)
                    && (stripped.contains(':') || stripped.contains('/'))
                {
                    continue;
                }
                if let Some(wikitext) = page["revisions"][0]["slots"]["main"]["*"].as_str() {
                    if wikitext
                        .trim_start()
                        .to_ascii_uppercase()
                        .starts_with("#REDIRECT")
                    {
                        continue;
                    }
                    pages_read += 1;
                    let plain = strip_wikitext_markup(wikitext);
                    collect_clean_words(&plain, policy, words);
                }
            }
        }
        match json["continue"]["gapcontinue"].as_str() {
            Some(next) if !next.is_empty() => gapcontinue = Some(next.to_owned()),
            _ => break,
        }
    }
    Ok(pages_read)
}

pub(crate) fn push_record(
    records: &mut Vec<SourceRecord>,
    id: &str,
    name: &str,
    url: &str,
    license: &str,
    bytes: &[u8],
) {
    if records.iter().any(|r| r.url == url) {
        return;
    }
    records.push(SourceRecord {
        id: id.to_owned(),
        name: name.to_owned(),
        url: url.to_owned(),
        license: license.to_owned(),
        sha256: const_hex::encode(Sha256::digest(bytes)),
        bytes: bytes.len(),
    });
}

fn percent_encode_param(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
