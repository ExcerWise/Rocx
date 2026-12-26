#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use crate::dict_pack::bundle::{CompiledLanguageDict, PackMeta, write_pack_to_repo};
use crate::dict_pack::hunspell_gen::{AffixProfile, build_and_validate_hunspell_profile};
use crate::dict_pack::normalize::{
    CleanPolicy, collect_clean_words, extract_lexc_stems, extract_unimorph_forms,
};
use crate::dict_pack::sources::{
    CachedFetcher, SourceRecord, fetch_ud_tokens, fetch_wiktionary_category_words, load_ids_forms,
    push_record, record_wikimedia_source,
};

pub const KAL_COMMIT: &str = "0e45f0b0432b193b0797cdbe00bfce60edfa9bfc";
pub const LUT_COMMIT: &str = "d45d8affd474e5fea15c527d6e3d00da446b3e5e";
pub const YUA_COMMIT: &str = "bc2b82dad7c66c524c367f539de6a6ebc5bf1765";
pub const QUC_COMMIT: &str = "2af33808e732978a07ff3ae5fd6488052cb690ad";
pub const UD_ESS_COMMIT: &str = "9e34df7c29b36f97beb848b6920f926efe6a5407";
pub const UD_QUC_COMMIT: &str = "59adf944c31690dbd4747a0e359c53c10ef9861e";
pub const UD_NHI_COMMIT: &str = "4d846845d2bc1e86c221471a63f54426f9695c7c";
pub const UNIMORPH_NAV_COMMIT: &str = "7ca00e86d03bbd3aaedd5291c53b3813ef521832";

/// Upstream `.lexc` source descriptor: `(id, repo, commit, path, license)`.
pub type LexcSource = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

/// Specification of a North American Indigenous language target compiled into the pack.
#[derive(Debug, Clone, Copy)]
pub struct NaLanguageSpec {
    pub bcp47: &'static str,
    pub display_name: &'static str,
    pub native_name: &'static str,
    pub family: &'static str,
    pub policy: CleanPolicy,
    pub affix_profile: AffixProfile,
    pub sample_checks: &'static [&'static str],
    pub lexc_sources: &'static [LexcSource],
    pub ud_conllu: Option<(&'static str, &'static str, &'static str)>,
    pub unimorph: Option<(&'static str, &'static str, &'static str, &'static str)>,
    pub en_wikt_cats: &'static [&'static str],
    pub ids_lang_id: Option<&'static str>,
}

const NA_LATIN_POLICY: CleanPolicy = CleanPolicy {
    allow_ascii_latin: true,
    allow_barred_vowels: true,
    allow_saltillo_glottal: false,
    allow_initial_apostrophe: true,
    allow_extended_latin: true,
    allow_medial_colon: false,
    allow_cherokee: false,
    allow_ucas: false,
};

const NA_GLOTTAL_POLICY: CleanPolicy = CleanPolicy {
    allow_saltillo_glottal: true,
    ..NA_LATIN_POLICY
};

const NA_COLON_POLICY: CleanPolicy = CleanPolicy {
    allow_medial_colon: true,
    ..NA_LATIN_POLICY
};

const CHEROKEE_POLICY: CleanPolicy = CleanPolicy {
    allow_ascii_latin: false,
    allow_barred_vowels: false,
    allow_saltillo_glottal: false,
    allow_initial_apostrophe: false,
    allow_extended_latin: false,
    allow_medial_colon: false,
    allow_cherokee: true,
    allow_ucas: false,
};

const DUAL_UCAS_LATIN_POLICY: CleanPolicy = CleanPolicy {
    allow_ucas: true,
    ..NA_LATIN_POLICY
};

const NA_LATIN_AFFIX: AffixProfile = AffixProfile::NorthAmericanLatin {
    include_saltillo_wordchar: false,
    include_medial_colon: false,
};

const NA_GLOTTAL_AFFIX: AffixProfile = AffixProfile::NorthAmericanLatin {
    include_saltillo_wordchar: true,
    include_medial_colon: false,
};

const NA_COLON_AFFIX: AffixProfile = AffixProfile::NorthAmericanLatin {
    include_saltillo_wordchar: false,
    include_medial_colon: true,
};

const KAL_LEXC: &[LexcSource] = &[
    (
        "giellalt-kal-nouns",
        "giellalt/lang-kal",
        KAL_COMMIT,
        "src/fst/morphology/stems/nouns.lexc",
        "GPL-3.0",
    ),
    (
        "giellalt-kal-numerals",
        "giellalt/lang-kal",
        KAL_COMMIT,
        "src/fst/morphology/stems/numerals.lexc",
        "GPL-3.0",
    ),
    (
        "giellalt-kal-particles",
        "giellalt/lang-kal",
        KAL_COMMIT,
        "src/fst/morphology/stems/particles.lexc",
        "GPL-3.0",
    ),
    (
        "giellalt-kal-pronouns",
        "giellalt/lang-kal",
        KAL_COMMIT,
        "src/fst/morphology/stems/pronouns.lexc",
        "GPL-3.0",
    ),
    (
        "giellalt-kal-proper",
        "giellalt/lang-kal",
        KAL_COMMIT,
        "src/fst/morphology/stems/propernouns.lexc",
        "GPL-3.0",
    ),
];

const LUT_LEXC: &[LexcSource] = &[
    (
        "giellalt-lut-adj",
        "giellalt/lang-lut",
        LUT_COMMIT,
        "src/fst/morphology/stems/adjectives.lexc",
        "LGPL-3.0",
    ),
    (
        "giellalt-lut-adp",
        "giellalt/lang-lut",
        LUT_COMMIT,
        "src/fst/morphology/stems/adpositions.lexc",
        "LGPL-3.0",
    ),
    (
        "giellalt-lut-adv",
        "giellalt/lang-lut",
        LUT_COMMIT,
        "src/fst/morphology/stems/adverbs.lexc",
        "LGPL-3.0",
    ),
    (
        "giellalt-lut-conj",
        "giellalt/lang-lut",
        LUT_COMMIT,
        "src/fst/morphology/stems/conjunctors.lexc",
        "LGPL-3.0",
    ),
    (
        "giellalt-lut-ij",
        "giellalt/lang-lut",
        LUT_COMMIT,
        "src/fst/morphology/stems/interjections.lexc",
        "LGPL-3.0",
    ),
    (
        "giellalt-lut-nouns",
        "giellalt/lang-lut",
        LUT_COMMIT,
        "src/fst/morphology/stems/nouns.lexc",
        "LGPL-3.0",
    ),
    (
        "giellalt-lut-newwords",
        "giellalt/lang-lut",
        LUT_COMMIT,
        "src/fst/morphology/stems/nouns_newwords.lexc",
        "LGPL-3.0",
    ),
    (
        "giellalt-lut-num",
        "giellalt/lang-lut",
        LUT_COMMIT,
        "src/fst/morphology/stems/numerals.lexc",
        "LGPL-3.0",
    ),
    (
        "giellalt-lut-pron",
        "giellalt/lang-lut",
        LUT_COMMIT,
        "src/fst/morphology/stems/pronouns.lexc",
        "LGPL-3.0",
    ),
    (
        "giellalt-lut-proper",
        "giellalt/lang-lut",
        LUT_COMMIT,
        "src/fst/morphology/stems/propernouns.lexc",
        "LGPL-3.0",
    ),
];

const YUA_LEXC: &[LexcSource] = &[(
    "apertium-yua-lexc",
    "apertium/apertium-yua",
    YUA_COMMIT,
    "apertium-yua.yua.lexc",
    "GPL-3.0",
)];

const QUC_LEXC: &[LexcSource] = &[(
    "apertium-quc-lexc",
    "apertium/apertium-quc",
    QUC_COMMIT,
    "apertium-quc.quc.lexc",
    "GPL-3.0",
)];

/// Target North American Indigenous languages evaluated for inclusion (`>= 300` words gate).
pub const NA_TARGET_LANGUAGES: &[NaLanguageSpec] = &[
    NaLanguageSpec {
        bcp47: "nv-US",
        display_name: "Navajo",
        native_name: "Diné bizaad",
        family: "Athabaskan (Na-Dene)",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &["abid", "shibid"],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: Some(("unimorph/nav", UNIMORPH_NAV_COMMIT, "nav", "CC-BY-SA-3.0")),
        en_wikt_cats: &["Category:Navajo lemmas", "Category:Navajo non-lemma forms"],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "chr-US",
        display_name: "Cherokee",
        native_name: "ᏣᎳᎩ ᎦᏬᏂᎯᏍᏗ",
        family: "Iroquoian",
        policy: CHEROKEE_POLICY,
        affix_profile: AffixProfile::NonLatinScript,
        sample_checks: &["ᎠᎢ"],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &[
            "Category:Cherokee lemmas",
            "Category:Cherokee non-lemma forms",
        ],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "kl-GL",
        display_name: "Kalaallisut (Greenlandic)",
        native_name: "Kalaallisut",
        family: "Inuit-Yupik-Unangan",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &["aaffanniaq", "alleroq"],
        lexc_sources: KAL_LEXC,
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &[
            "Category:Greenlandic lemmas",
            "Category:Greenlandic non-lemma forms",
        ],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "iu-CA",
        display_name: "Inuktitut",
        native_name: "ᐃᓄᒃᑎᑐᑦ",
        family: "Inuit-Yupik-Unangan",
        policy: DUAL_UCAS_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &["aanniaq", "aasivaq"],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &[
            "Category:Inuktitut lemmas",
            "Category:Inuktitut non-lemma forms",
        ],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "crk-CA",
        display_name: "Plains Cree",
        native_name: "ᓀᐦᐃᔭᐍᐏᐣ / nêhiyawêwin",
        family: "Algic (Algonquian)",
        policy: DUAL_UCAS_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &["acâhkos", "amisk"],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &[
            "Category:Plains Cree lemmas",
            "Category:Plains Cree non-lemma forms",
        ],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "oj-CA",
        display_name: "Ojibwe",
        native_name: "Anishinaabemowin",
        family: "Algic (Algonquian)",
        policy: DUAL_UCAS_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &["abinoojiinh", "abwaan"],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &["Category:Ojibwe lemmas", "Category:Ojibwe non-lemma forms"],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "ess-US",
        display_name: "Siberian / St. Lawrence Yupik",
        native_name: "Yupigestun",
        family: "Inuit-Yupik-Unangan",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: Some((
            "UniversalDependencies/UD_Yupik-SLI",
            UD_ESS_COMMIT,
            "ess_sli-ud-test.conllu",
        )),
        unimorph: None,
        en_wikt_cats: &[],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "lut-US",
        display_name: "Lushootseed",
        native_name: "dxʷləšucid",
        family: "Salishan",
        policy: NA_GLOTTAL_POLICY,
        affix_profile: NA_GLOTTAL_AFFIX,
        sample_checks: &["biac"],
        lexc_sources: LUT_LEXC,
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &["Category:Lushootseed lemmas"],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "lkt-US",
        display_name: "Lakota",
        native_name: "Lakȟótiyapi",
        family: "Siouan",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &["akáŋwowapi", "akénuŋpa"],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &["Category:Lakota lemmas", "Category:Lakota non-lemma forms"],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "dak-US",
        display_name: "Dakota",
        native_name: "Dakhótiyapi",
        family: "Siouan",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &["Category:Dakota lemmas"],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "moh-CA",
        display_name: "Mohawk",
        native_name: "Kanienʼkéha",
        family: "Iroquoian",
        policy: NA_COLON_POLICY,
        affix_profile: NA_COLON_AFFIX,
        sample_checks: &["ahsénhaton", "ahsónthen"],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &["Category:Mohawk lemmas", "Category:Mohawk non-lemma forms"],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "cic-US",
        display_name: "Chickasaw",
        native_name: "Chikashshanompa'",
        family: "Muskogean",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &[
            "Category:Chickasaw lemmas",
            "Category:Chickasaw non-lemma forms",
        ],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "cho-US",
        display_name: "Choctaw",
        native_name: "Chahta Anumpa",
        family: "Muskogean",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &[
            "Category:Choctaw lemmas",
            "Category:Choctaw non-lemma forms",
        ],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "akz-US",
        display_name: "Alabama",
        native_name: "Albaamo innaaɬiilka",
        family: "Muskogean",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &["Category:Alabama lemmas"],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "tli-US",
        display_name: "Tlingit",
        native_name: "Lingít",
        family: "Na-Dene",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &[
            "Category:Tlingit lemmas",
            "Category:Tlingit non-lemma forms",
        ],
        ids_lang_id: Some("228"),
    },
    NaLanguageSpec {
        bcp47: "hdn-CA",
        display_name: "Northern Haida",
        native_name: "X̱aat Kíl",
        family: "Haida",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &[],
        ids_lang_id: Some("227"),
    },
    NaLanguageSpec {
        bcp47: "nuk-CA",
        display_name: "Nuu-chah-nulth",
        native_name: "Nuučaan̓uł",
        family: "Wakashan",
        policy: NA_GLOTTAL_POLICY,
        affix_profile: NA_GLOTTAL_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &[],
        ids_lang_id: Some("230"),
    },
    NaLanguageSpec {
        bcp47: "chl-US",
        display_name: "Cahuilla",
        native_name: "Iviatim",
        family: "Uto-Aztecan",
        policy: NA_GLOTTAL_POLICY,
        affix_profile: NA_GLOTTAL_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &["Category:Cahuilla lemmas"],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "twf-US",
        display_name: "Taos",
        native_name: "Təotho",
        family: "Kiowa-Tanoan",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &["Category:Taos lemmas"],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "apw-US",
        display_name: "Western Apache",
        native_name: "Ndee biyáti'",
        family: "Athabaskan (Na-Dene)",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &["Category:Western Apache lemmas"],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "hop-US",
        display_name: "Hopi",
        native_name: "Hopilàvayi",
        family: "Uto-Aztecan",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &["Category:Hopi lemmas", "Category:Hopi non-lemma forms"],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "zun-US",
        display_name: "Zuni",
        native_name: "Shiwi'ma",
        family: "Isolate (Zuni)",
        policy: NA_GLOTTAL_POLICY,
        affix_profile: NA_GLOTTAL_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &[],
        ids_lang_id: Some("226"),
    },
    NaLanguageSpec {
        bcp47: "nci-MX",
        display_name: "Classical Nahuatl",
        native_name: "Nāhuatlahtōlli",
        family: "Uto-Aztecan",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &["acacalotl"],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &[
            "Category:Classical Nahuatl lemmas",
            "Category:Classical Nahuatl non-lemma forms",
        ],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "nhn-MX",
        display_name: "Central Nahuatl",
        native_name: "Nawatl",
        family: "Uto-Aztecan",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &[
            "Category:Central Nahuatl lemmas",
            "Category:Central Nahuatl non-lemma forms",
        ],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "nhi-MX",
        display_name: "Western Sierra Puebla Nahuatl",
        native_name: "Nahuatl",
        family: "Uto-Aztecan",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: Some((
            "UniversalDependencies/UD_Western_Sierra_Puebla_Nahuatl-MesoTree",
            UD_NHI_COMMIT,
            "nhi_mesotree-ud-test.conllu",
        )),
        unimorph: None,
        en_wikt_cats: &[],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "azz-MX",
        display_name: "Highland Puebla Nahuatl",
        native_name: "Masehualtajtol",
        family: "Uto-Aztecan",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &[],
        ids_lang_id: Some("222"),
    },
    NaLanguageSpec {
        bcp47: "yua-MX",
        display_name: "Yucatec Maya",
        native_name: "Maaya t'aan",
        family: "Mayan",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &["aak'", "aalak'"],
        lexc_sources: YUA_LEXC,
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &[
            "Category:Yucatec Maya lemmas",
            "Category:Yucatec Maya non-lemma forms",
        ],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "quc-GT",
        display_name: "K'iche'",
        native_name: "Qatzijob'al",
        family: "Mayan",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &["jacha'"],
        lexc_sources: QUC_LEXC,
        ud_conllu: Some((
            "UniversalDependencies/UD_Kiche-IU",
            UD_QUC_COMMIT,
            "quc_iu-ud-test.conllu",
        )),
        unimorph: None,
        en_wikt_cats: &["Category:K'iche' lemmas"],
        ids_lang_id: None,
    },
    NaLanguageSpec {
        bcp47: "sei-MX",
        display_name: "Seri",
        native_name: "Cmiique Iitom",
        family: "Isolate (Seri)",
        policy: NA_LATIN_POLICY,
        affix_profile: NA_LATIN_AFFIX,
        sample_checks: &[],
        lexc_sources: &[],
        ud_conllu: None,
        unimorph: None,
        en_wikt_cats: &[],
        ids_lang_id: Some("225"),
    },
];

/// Compiled pack output summary returned by [`build_na_indigenous_pack`].
pub struct NaBuildResult {
    pub compiled: Vec<CompiledLanguageDict>,
    pub excluded: Vec<(String, usize)>,
    pub zip_sha: String,
    pub zip_bytes: usize,
}

/// Builds the North American Indigenous Languages dictionary pack into `out_dir`.
pub fn build_na_indigenous_pack(
    out_dir: &std::path::Path,
    fetcher: &CachedFetcher,
    classify_tier: fn(usize) -> Option<crate::dict_pack::bundle::LexiconTier>,
) -> Result<NaBuildResult, String> {
    let mut records = Vec::new();
    let mut compiled = Vec::new();
    let mut excluded = Vec::new();

    let ids_targets: BTreeSet<&str> = NA_TARGET_LANGUAGES
        .iter()
        .filter_map(|l| l.ids_lang_id)
        .collect();
    let ids_map = load_ids_forms(fetcher, &ids_targets, &mut records)?;

    for spec in NA_TARGET_LANGUAGES {
        match compile_na_language(spec, fetcher, &ids_map, &mut records, classify_tier)? {
            Ok(dict) => compiled.push(dict),
            Err(count) => excluded.push((spec.bcp47.to_owned(), count)),
        }
    }

    compiled.sort_by(|a, b| a.bcp47.cmp(&b.bcp47));
    let meta = PackMeta {
        id: "pack-na-indigenous".to_owned(),
        slug: "na-indigenous".to_owned(),
        display_name: "North American Indigenous Languages".to_owned(),
        license_summary: "CC-BY-4.0 / CC-BY-SA-3.0 / CC-BY-SA-4.0 / GPL-3.0 / LGPL-3.0".to_owned(),
    };
    let (zip_sha, zip_bytes) = write_pack_to_repo(out_dir, &meta, &compiled, &excluded, &records)?;
    Ok(NaBuildResult {
        compiled,
        excluded,
        zip_sha,
        zip_bytes,
    })
}

pub(crate) fn compile_na_language(
    spec: &NaLanguageSpec,
    fetcher: &CachedFetcher,
    ids_map: &BTreeMap<String, Vec<String>>,
    records: &mut Vec<SourceRecord>,
    classify_tier: fn(usize) -> Option<crate::dict_pack::bundle::LexiconTier>,
) -> Result<Result<CompiledLanguageDict, usize>, String> {
    let mut words = BTreeSet::new();
    let mut src_labels = Vec::new();
    let mut licenses = BTreeSet::new();

    collect_lexc_sources(
        spec,
        fetcher,
        records,
        &mut words,
        &mut src_labels,
        &mut licenses,
    )?;
    collect_na_ud_and_unimorph(
        spec,
        fetcher,
        records,
        &mut words,
        &mut src_labels,
        &mut licenses,
    )?;
    collect_na_wiktionary(
        spec,
        fetcher,
        records,
        &mut words,
        &mut src_labels,
        &mut licenses,
    )?;
    collect_na_ids(spec, ids_map, &mut words, &mut src_labels, &mut licenses);

    let Some(tier) = classify_tier(words.len()) else {
        return Ok(Err(words.len()));
    };

    let generated =
        build_and_validate_hunspell_profile(&words, spec.affix_profile, spec.sample_checks)?;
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

fn collect_lexc_sources(
    spec: &NaLanguageSpec,
    fetcher: &CachedFetcher,
    records: &mut Vec<SourceRecord>,
    words: &mut BTreeSet<String>,
    src_labels: &mut Vec<String>,
    licenses: &mut BTreeSet<String>,
) -> Result<(), String> {
    for &(id, repo, commit, path, license) in spec.lexc_sources {
        let url = format!("https://raw.githubusercontent.com/{repo}/{commit}/{path}");
        let content = fetcher.fetch_text(&url)?;
        push_record(records, id, repo, &url, license, content.as_bytes());
        let before = words.len();
        for stem in extract_lexc_stems(&content) {
            collect_clean_words(&stem, spec.policy, words);
        }
        if words.len() > before {
            if !src_labels.iter().any(|s| s == repo) {
                src_labels.push(repo.to_owned());
            }
            licenses.insert(license.to_owned());
        }
    }
    Ok(())
}

fn collect_na_ud_and_unimorph(
    spec: &NaLanguageSpec,
    fetcher: &CachedFetcher,
    records: &mut Vec<SourceRecord>,
    words: &mut BTreeSet<String>,
    src_labels: &mut Vec<String>,
    licenses: &mut BTreeSet<String>,
) -> Result<(), String> {
    if let Some((repo, commit, file)) = spec.ud_conllu {
        let tokens = fetch_ud_tokens(fetcher, repo, commit, file, records)?;
        let before = words.len();
        for tok in tokens {
            collect_clean_words(&tok, spec.policy, words);
        }
        if words.len() > before {
            src_labels.push(repo.to_owned());
            licenses.insert("CC-BY-SA-4.0".to_owned());
        }
    }
    if let Some((repo, commit, file, license)) = spec.unimorph {
        let url = format!("https://raw.githubusercontent.com/{repo}/{commit}/{file}");
        let content = fetcher.fetch_text(&url)?;
        push_record(records, repo, repo, &url, license, content.as_bytes());
        let before = words.len();
        for form in extract_unimorph_forms(&content) {
            collect_clean_words(&form, spec.policy, words);
        }
        if words.len() > before {
            src_labels.push(repo.to_owned());
            licenses.insert(license.to_owned());
        }
    }
    Ok(())
}

fn collect_na_wiktionary(
    spec: &NaLanguageSpec,
    fetcher: &CachedFetcher,
    records: &mut Vec<SourceRecord>,
    words: &mut BTreeSet<String>,
    src_labels: &mut Vec<String>,
    licenses: &mut BTreeSet<String>,
) -> Result<(), String> {
    let before = words.len();
    for cat in spec.en_wikt_cats {
        let _ =
            fetch_wiktionary_category_words(fetcher, "en.wiktionary.org", cat, spec.policy, words)?;
    }
    if words.len() > before {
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
    Ok(())
}

fn collect_na_ids(
    spec: &NaLanguageSpec,
    ids_map: &BTreeMap<String, Vec<String>>,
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
}
