use crate::ProofError;

const WOOORM_RAW_BASE: &str =
    "https://raw.githubusercontent.com/wooorm/dictionaries/8cfea406b505e4d7df52d5a19bce525df98c54ab/dictionaries/";
const LO_RAW_BASE: &str =
    "https://raw.githubusercontent.com/LibreOffice/dictionaries/79195b017e6d70151337856c59e7d13d311d6630/";
const ROCX_DICTS_COMMIT: &str = "a75f65a22b559d58d351b2cfb57d65ec809074f4";
const ROCX_DICTS_RAW_BASE: &str =
    "https://raw.githubusercontent.com/ExcerWise/rocx-dictionaries/a75f65a22b559d58d351b2cfb57d65ec809074f4/";
const ALLOWED_CATALOG_URL_PREFIX: &str = "https://raw.githubusercontent.com/";

/// Category of a downloadable extended proofing pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PackKind {
    /// Hunspell spellcheck dictionary (`.aff` + `.dic`).
    Dictionary,
    /// Multi-language downloadable Hunspell dictionary bundle (`.zip`).
    DictionaryBundle,
    /// MyThes synonym/antonym thesaurus (`.dat`).
    Thesaurus,
}

/// Role of an individual file within a downloadable proofing pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PackFileRole {
    /// Hunspell affix rules file (`.aff`).
    Aff,
    /// Hunspell dictionary stem wordlist (`.dic`).
    Dic,
    /// Deterministic ZIP archive containing paired `<lang>.{aff,dic}` files.
    BundleZip,
    /// MyThes data payload (`.dat`).
    ThesaurusDat,
}

/// Member language descriptor within a [`PackKind::DictionaryBundle`] catalog pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BundleMemberSpec {
    /// Canonical BCP-47 language tag (e.g. `"yrl-BR"` or `"gug"`).
    pub language: &'static str,
    /// Human-readable English display name for Language Picker and Settings UI.
    pub display_name: &'static str,
}

/// Single upstream file belonging to a [`DownloadablePackSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadablePackFile {
    /// Role of this file within the pack.
    pub role: PackFileRole,
    /// Pinned HTTPS URL on `raw.githubusercontent.com`.
    pub url: &'static str,
    /// Expected lowercase hex SHA-256 digest of the raw upstream file.
    pub sha256: &'static str,
}

/// Static catalog descriptor for an extended downloadable dictionary or thesaurus pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadablePackSpec {
    /// Stable catalog identifier (e.g. `"dict-de-DE"` or `"thes-de"`).
    pub id: &'static str,
    /// Canonical BCP-47 language tag (e.g. `"de-DE"` or `"de"`).
    pub language: &'static str,
    /// Human-readable English display name for Settings UI.
    pub display_name: &'static str,
    /// Pack type (Hunspell dictionary or MyThes thesaurus).
    pub kind: PackKind,
    /// Upstream license identifier shown before download.
    pub license: &'static str,
    /// Upstream project attribution label.
    pub upstream: &'static str,
    /// Approximate raw download size in KiB.
    pub approx_size_kb: u32,
    /// Pinned upstream files required to assemble the pack.
    pub files: &'static [DownloadablePackFile],
    /// Member languages included when `kind == PackKind::DictionaryBundle` (empty otherwise).
    pub members: &'static [BundleMemberSpec],
}

macro_rules! wooorm_dict_pack {
    ($id:expr, $lang:expr, $name:expr, $upstream:expr, $lic:expr, $kb:expr, $slug:expr, $aff_sha:expr, $dic_sha:expr) => {
        DownloadablePackSpec {
            id: $id,
            language: $lang,
            display_name: $name,
            kind: PackKind::Dictionary,
            license: $lic,
            upstream: $upstream,
            approx_size_kb: $kb,
            files: &[
                DownloadablePackFile {
                    role: PackFileRole::Aff,
                    url: concat!(
                        "https://raw.githubusercontent.com/wooorm/dictionaries/8cfea406b505e4d7df52d5a19bce525df98c54ab/dictionaries/",
                        $slug,
                        "/index.aff"
                    ),
                    sha256: $aff_sha,
                },
                DownloadablePackFile {
                    role: PackFileRole::Dic,
                    url: concat!(
                        "https://raw.githubusercontent.com/wooorm/dictionaries/8cfea406b505e4d7df52d5a19bce525df98c54ab/dictionaries/",
                        $slug,
                        "/index.dic"
                    ),
                    sha256: $dic_sha,
                },
            ],
            members: &[],
        }
    };
}

macro_rules! lo_thes_pack {
    ($id:expr, $lang:expr, $name:expr, $upstream:expr, $lic:expr, $kb:expr, $rel:expr, $sha:expr) => {
        DownloadablePackSpec {
            id: $id,
            language: $lang,
            display_name: $name,
            kind: PackKind::Thesaurus,
            license: $lic,
            upstream: $upstream,
            approx_size_kb: $kb,
            files: &[DownloadablePackFile {
                role: PackFileRole::ThesaurusDat,
                url: concat!(
                    "https://raw.githubusercontent.com/LibreOffice/dictionaries/79195b017e6d70151337856c59e7d13d311d6630/",
                    $rel
                ),
                sha256: $sha,
            }],
            members: &[],
        }
    };
}

const BR_INDIGENOUS_MEMBERS: &[BundleMemberSpec] = &[
    BundleMemberSpec {
        language: "apu-BR",
        display_name: "Apurinã",
    },
    BundleMemberSpec {
        language: "aqz-BR",
        display_name: "Akuntsú (Core Lexicon)",
    },
    BundleMemberSpec {
        language: "arr-BR",
        display_name: "Karo (Arara)",
    },
    BundleMemberSpec {
        language: "gub-BR",
        display_name: "Guajajara (Tenetehára)",
    },
    BundleMemberSpec {
        language: "gug",
        display_name: "Guaraní",
    },
    BundleMemberSpec {
        language: "gun-BR",
        display_name: "Mbyá Guaraní",
    },
    BundleMemberSpec {
        language: "kgp-BR",
        display_name: "Kaingang",
    },
    BundleMemberSpec {
        language: "mbc-BR",
        display_name: "Macushi",
    },
    BundleMemberSpec {
        language: "myu-BR",
        display_name: "Mundurukú (Core Lexicon)",
    },
    BundleMemberSpec {
        language: "tpn-BR",
        display_name: "Tupinambá (Old Tupi)",
    },
    BundleMemberSpec {
        language: "wau-BR",
        display_name: "Waurá",
    },
    BundleMemberSpec {
        language: "waw-BR",
        display_name: "Wai Wai",
    },
    BundleMemberSpec {
        language: "yrl-BR",
        display_name: "Nheengatu",
    },
];

const NA_INDIGENOUS_MEMBERS: &[BundleMemberSpec] = &[
    BundleMemberSpec {
        language: "akz-US",
        display_name: "Alabama (Core Lexicon)",
    },
    BundleMemberSpec {
        language: "apw-US",
        display_name: "Western Apache",
    },
    BundleMemberSpec {
        language: "azz-MX",
        display_name: "Highland Puebla Nahuatl",
    },
    BundleMemberSpec {
        language: "chl-US",
        display_name: "Cahuilla",
    },
    BundleMemberSpec {
        language: "cho-US",
        display_name: "Choctaw",
    },
    BundleMemberSpec {
        language: "chr-US",
        display_name: "Cherokee",
    },
    BundleMemberSpec {
        language: "cic-US",
        display_name: "Chickasaw",
    },
    BundleMemberSpec {
        language: "crk-CA",
        display_name: "Plains Cree",
    },
    BundleMemberSpec {
        language: "dak-US",
        display_name: "Dakota",
    },
    BundleMemberSpec {
        language: "ess-US",
        display_name: "Siberian / St. Lawrence Yupik",
    },
    BundleMemberSpec {
        language: "hdn-CA",
        display_name: "Northern Haida (Core Lexicon)",
    },
    BundleMemberSpec {
        language: "hop-US",
        display_name: "Hopi (Core Lexicon)",
    },
    BundleMemberSpec {
        language: "iu-CA",
        display_name: "Inuktitut",
    },
    BundleMemberSpec {
        language: "kl-GL",
        display_name: "Kalaallisut (Greenlandic)",
    },
    BundleMemberSpec {
        language: "lkt-US",
        display_name: "Lakota",
    },
    BundleMemberSpec {
        language: "lut-US",
        display_name: "Lushootseed",
    },
    BundleMemberSpec {
        language: "moh-CA",
        display_name: "Mohawk",
    },
    BundleMemberSpec {
        language: "nci-MX",
        display_name: "Classical Nahuatl",
    },
    BundleMemberSpec {
        language: "nhi-MX",
        display_name: "Western Sierra Puebla Nahuatl",
    },
    BundleMemberSpec {
        language: "nhn-MX",
        display_name: "Central Nahuatl",
    },
    BundleMemberSpec {
        language: "nuk-CA",
        display_name: "Nuu-chah-nulth (Core Lexicon)",
    },
    BundleMemberSpec {
        language: "nv-US",
        display_name: "Navajo",
    },
    BundleMemberSpec {
        language: "oj-CA",
        display_name: "Ojibwe",
    },
    BundleMemberSpec {
        language: "quc-GT",
        display_name: "K'iche'",
    },
    BundleMemberSpec {
        language: "sei-MX",
        display_name: "Seri",
    },
    BundleMemberSpec {
        language: "tli-US",
        display_name: "Tlingit",
    },
    BundleMemberSpec {
        language: "twf-US",
        display_name: "Taos (Core Lexicon)",
    },
    BundleMemberSpec {
        language: "yua-MX",
        display_name: "Yucatec Maya",
    },
    BundleMemberSpec {
        language: "zun-US",
        display_name: "Zuni",
    },
];

/// Curated catalog of extended Hunspell dictionaries and MyThes thesauri available for on-demand download.
pub const EXTENDED_PACK_CATALOG: &[DownloadablePackSpec] = &[
    // Extended Dictionaries
    wooorm_dict_pack!(
        "dict-de-DE",
        "de-DE",
        "German (Germany) — Extended",
        "igerman98",
        "GPL-2.0 / GPL-3.0",
        1111,
        "de",
        "57fdd1b16aac2131003c91e0cf2a488becb970382a402a9ce089307301cb3ef0",
        "b5c781a0cf6f285fb6b9b8ab02fbea104b987104a1efdda8a835837e89e3ec77"
    ),
    wooorm_dict_pack!(
        "dict-it-IT",
        "it-IT",
        "Italian (Italy) — Extended",
        "LibreItalia",
        "GPL-3.0",
        1334,
        "it",
        "5770cd3e16d494c045b4a9a4a9fcd7962577e642d0384a7129c020a12cdd2c79",
        "b1348fbdb6f441ea9dd7e33b2cfcb96ead39ccd5e48bf894972774cd5aa86abb"
    ),
    wooorm_dict_pack!(
        "dict-pl-PL",
        "pl-PL",
        "Polish",
        "sjp.pl",
        "MPL-2.0",
        4836,
        "pl",
        "de7b54a8fa37562d58b481cf3d87a63e3dcc2d74021f6403eb0e4f5df9ecc225",
        "74b6155391025419967c26913541b55b36d58e80b1028037d4a0b8ddcb18d0b7"
    ),
    wooorm_dict_pack!(
        "dict-ru-RU",
        "ru-RU",
        "Russian",
        "LibreOffice",
        "BSD-3-Clause",
        3461,
        "ru",
        "38ce7d4af78e211e9bafe4bf7e3d6a2c420591136cb738ec6648f8fdf6524cd7",
        "f6047416a0204adbecf3a451b874ec8a97ee37e2cbc714466ef04d8dbcc0d6fc"
    ),
    wooorm_dict_pack!(
        "dict-tr-TR",
        "tr-TR",
        "Turkish",
        "Turkish Spellcheck",
        "MIT",
        9139,
        "tr",
        "6a390c79b054ad427cf9a6bf6de43463953cc1918e7f727e9dd4ebd4f9702f42",
        "dc1d8f7724f4aefd117274678de431e4ea1765f2e02e6983b6ca48cbf5a7fc7c"
    ),
    DownloadablePackSpec {
        id: "dict-ar",
        language: "ar",
        display_name: "Arabic",
        kind: PackKind::Dictionary,
        license: "MPL-1.1",
        upstream: "Ayaspell",
        approx_size_kb: 7133,
        files: &[
            DownloadablePackFile {
                role: PackFileRole::Aff,
                url: concat!(
                    "https://raw.githubusercontent.com/LibreOffice/dictionaries/79195b017e6d70151337856c59e7d13d311d6630/",
                    "ar/ar.aff"
                ),
                sha256: "cec30b8621001e49618feb05aec1984c5fcfbf7d2ec309901d5cbf66585217a3",
            },
            DownloadablePackFile {
                role: PackFileRole::Dic,
                url: concat!(
                    "https://raw.githubusercontent.com/LibreOffice/dictionaries/79195b017e6d70151337856c59e7d13d311d6630/",
                    "ar/ar.dic"
                ),
                sha256: "2a3e5367f61c1583734db9d66734f5603e6be5c2d227cf5c5cd7e4ca586e34fe",
            },
        ],
        members: &[],
    },
    wooorm_dict_pack!(
        "dict-sv-SE",
        "sv-SE",
        "Swedish",
        "DSSO",
        "LGPL-3.0",
        2307,
        "sv",
        "ff8ddb979daa9f128e7489ece5edd666ada7af787933221543b7cecb2b3ed478",
        "540ff8d0d9b05aae66dd919625d3a0bd25026d1e157027e6602e5dd11a07b645"
    ),
    wooorm_dict_pack!(
        "dict-da-DK",
        "da-DK",
        "Danish",
        "Stavekontrolden",
        "MPL-1.1",
        3712,
        "da",
        "cb5ef704de0ab8575c883c97981d5d242260c7ebe47b28c15c205443aca15976",
        "9a12345e1881c96f18cc460dbd062e47509571d5f2a2a9bf041da169856dc19e"
    ),
    wooorm_dict_pack!(
        "dict-pt-PT",
        "pt-PT",
        "Portuguese (Portugal)",
        "Natura",
        "MPL-1.1",
        1534,
        "pt-PT",
        "975a209fcc892cb382fa5f34a28c391a39668661ce373ae071287809c5fcae24",
        "fcac21564163586df74ba88cde362bb75560548b35bcaa780558c8f97f43de04"
    ),
    wooorm_dict_pack!(
        "dict-uk-UA",
        "uk-UA",
        "Ukrainian",
        "spell-uk",
        "GPL-3.0",
        8493,
        "uk",
        "4243327a3aa19c6db5a4fb2e0c4e3eba6ad26e7ccb8a3f4e634c28d9a2d18956",
        "48cbe32567a2c3c98f83d437bcd84ad3c11310e9df4d6c15d888b1e67654be31"
    ),
    wooorm_dict_pack!(
        "dict-en-AU",
        "en-AU",
        "English (Australia)",
        "SCOWL",
        "MIT / BSD",
        544,
        "en-AU",
        "8ae1f19d4840d957728ad90555d5a8dff6cc5c046279c95ff0c00fc0a0136c7b",
        "aa07c46571f306b79fc1bc534357ed357af15687381b26f891ba66e8a2caed89"
    ),
    wooorm_dict_pack!(
        "dict-en-CA",
        "en-CA",
        "English (Canada)",
        "SCOWL",
        "MIT / BSD",
        542,
        "en-CA",
        "8ae1f19d4840d957728ad90555d5a8dff6cc5c046279c95ff0c00fc0a0136c7b",
        "53096689870246a78fa408b1e7a8c49bc140bd466a84a384cfb509445fff7173"
    ),
    wooorm_dict_pack!(
        "dict-ko-KR",
        "ko-KR",
        "Korean",
        "hunspell-dict-ko",
        "GPL-2.0 / LGPL-2.1 / MPL-1.1",
        13632,
        "ko",
        "7b8930ce1357691591a3c38afc9cba787ec6dce0e30d0438bd156c4b4c94dbdf",
        "ea275b5fe256925a95f9192a173f7c3d3c2480fa748371c64b89d7e0cc531b1d"
    ),
    // Multi-Language Dictionary Bundles
    DownloadablePackSpec {
        id: "pack-br-indigenous",
        language: "mul",
        display_name: "Brazilian Indigenous Languages (13 languages)",
        kind: PackKind::DictionaryBundle,
        license: "CC-BY-4.0 / CC-BY-SA-4.0 / MPL-2.0",
        upstream: "ExcerWise/rocx-dictionaries",
        approx_size_kb: 86,
        files: &[DownloadablePackFile {
            role: PackFileRole::BundleZip,
            url: concat!(
                "https://raw.githubusercontent.com/ExcerWise/rocx-dictionaries/",
                "a75f65a22b559d58d351b2cfb57d65ec809074f4/",
                "packs/br-indigenous-v1.zip"
            ),
            sha256: "ad1698c0589b918530d4ade0f071fe66ce7b6bb2d2a57e1af2ec67546229542a",
        }],
        members: BR_INDIGENOUS_MEMBERS,
    },
    DownloadablePackSpec {
        id: "pack-na-indigenous",
        language: "mul",
        display_name: "North American Indigenous Languages (29 languages)",
        kind: PackKind::DictionaryBundle,
        license: "CC-BY-4.0 / CC-BY-SA / GPL-3.0 / LGPL-3.0",
        upstream: "ExcerWise/rocx-dictionaries",
        approx_size_kb: 384,
        files: &[DownloadablePackFile {
            role: PackFileRole::BundleZip,
            url: concat!(
                "https://raw.githubusercontent.com/ExcerWise/rocx-dictionaries/",
                "a75f65a22b559d58d351b2cfb57d65ec809074f4/",
                "packs/na-indigenous-v1.zip"
            ),
            sha256: "362b9eaf73a3bea1e8f13ed0ce423bec5ff2c0a2aff6e41186752bfc7d78a671",
        }],
        members: NA_INDIGENOUS_MEMBERS,
    },
    // Extended Thesauri
    lo_thes_pack!(
        "thes-de",
        "de",
        "German Thesaurus",
        "OpenThesaurus",
        "LGPL-2.1+ / CC-BY-SA",
        30921,
        "de/th_de_DE_v2.dat",
        "cae18340c59738350b8abe7d7822edb76a8f26d177c3f7cdc68fb0187ca25693"
    ),
    lo_thes_pack!(
        "thes-fr",
        "fr",
        "French Thesaurus",
        "Dicollecte",
        "LGPL-2.1+",
        4689,
        "fr_FR/dictionaries/thes_fr.dat",
        "52efa736c37f98d7f0abfe5dd4345b6f712880ca0ca664c15a8168d9475a0b46"
    ),
    lo_thes_pack!(
        "thes-es",
        "es",
        "Spanish Thesaurus",
        "OpenThesaurus-es",
        "LGPL-2.1",
        2809,
        "es/th_es_v2.dat",
        "ee0b7ad7dfede636aa5d5509cbbcbab59bef4cb8cbdff01f9528b15bd139b889"
    ),
    lo_thes_pack!(
        "thes-it",
        "it",
        "Italian Thesaurus",
        "LibreItalia",
        "GPL-3.0",
        2077,
        "it_IT/th_it_IT_v2.dat",
        "96af44562d73ec56dbaacce04588f6a3b7569d581542d9518f64b7c5b1926bcf"
    ),
    lo_thes_pack!(
        "thes-pt-BR",
        "pt-BR",
        "Portuguese (Brazil) Thesaurus",
        "LibreOffice",
        "BSD-3-Clause",
        14838,
        "pt_BR/th_pt_BR.dat",
        "0dae83c0b75e53837ef220431da049c716fa954f99fb77578eebf4e93d261af0"
    ),
    lo_thes_pack!(
        "thes-pl",
        "pl",
        "Polish Thesaurus",
        "LibreOffice",
        "LGPL-2.1+",
        2617,
        "pl_PL/th_pl_PL_v2.dat",
        "8f1e562647c9f3816fb760338ffa17df54bd13ae0150b07dd039b98c4e693bd1"
    ),
    lo_thes_pack!(
        "thes-ru",
        "ru",
        "Russian Thesaurus",
        "LibreOffice",
        "LGPL-2.1+",
        2765,
        "ru_RU/th_ru_RU_M_aot_and_v2.dat",
        "b1993e269c5d631ce8777bd29f16069ff520605fdce5d07982c5a17d5c26ceec"
    ),
    lo_thes_pack!(
        "thes-sv",
        "sv",
        "Swedish Thesaurus",
        "LibreOffice",
        "LGPL-2.1+",
        491,
        "sv_SE/th_sv_SE.dat",
        "cde2b2041f721d88441a756ce9b58e70bee47594132a33d9013e5e9a9750a7fc"
    ),
    lo_thes_pack!(
        "thes-da",
        "da",
        "Danish Thesaurus",
        "LibreOffice",
        "MPL-1.1",
        4289,
        "da_DK/th_da_DK.dat",
        "564b6cea0b2b4ab9ac45b8dc3f3e847622a867508d48fb847553db42bec284b8"
    ),
    lo_thes_pack!(
        "thes-ar",
        "ar",
        "Arabic Thesaurus",
        "Ayaspell",
        "MPL-1.1",
        620,
        "ar/th_ar.dat",
        "ad5578cc74884bd9b3f296d734f96a43689406e6dec65492d1912be46e5d770b"
    ),
];

/// Looks up a static extended pack entry by its catalog identifier `id`.
#[must_use]
pub fn find_catalog_pack(id: &str) -> Option<&'static DownloadablePackSpec> {
    EXTENDED_PACK_CATALOG.iter().find(|spec| spec.id == id)
}

/// Resolves a human-readable display name for a bundled, catalog, or bundle-member language tag.
#[must_use]
pub fn catalog_language_display_name(tag: &str) -> Option<&'static str> {
    match tag {
        "en-US" => return Some("English (US)"),
        "en-GB" => return Some("English (UK)"),
        "de-DE" => return Some("Deutsch (Deutschland)"),
        "fr-FR" => return Some("Français"),
        "es-ES" => return Some("Español"),
        "it-IT" => return Some("Italiano"),
        "pt-BR" => return Some("Português (Brasil)"),
        "nl-NL" => return Some("Nederlands"),
        "ko-KR" => return Some("한국어"),
        _ => {}
    }
    if let Some(bundle) = crate::bundled::BUNDLES.iter().find(|b| b.locale == tag) {
        return Some(bundle.name);
    }
    for spec in EXTENDED_PACK_CATALOG {
        if spec.kind == PackKind::Dictionary && spec.language == tag {
            return Some(spec.display_name);
        }
        for member in spec.members {
            if member.language == tag {
                return Some(member.display_name);
            }
        }
    }
    None
}

/// Validates that `url` is a clean, pinned `https://raw.githubusercontent.com/...` URL
/// without traversal segments, control characters, backslashes, or userinfo `@`.
pub fn validate_catalog_url(url: &str) -> Result<(), ProofError> {
    if !url.starts_with(ALLOWED_CATALOG_URL_PREFIX) {
        return Err(ProofError::InvalidDictionary(format!(
            "pack URL must begin with `{ALLOWED_CATALOG_URL_PREFIX}`"
        )));
    }
    let rest = &url[ALLOWED_CATALOG_URL_PREFIX.len()..];
    if rest.is_empty()
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
        || url.contains('\\')
        || rest.contains('@')
        || rest.contains('#')
        || rest.split('/').any(|seg| seg == ".." || seg == ".")
    {
        return Err(ProofError::InvalidDictionary(format!(
            "pack URL `{url}` contains disallowed path or authority characters"
        )));
    }
    let _ = (WOOORM_RAW_BASE, LO_RAW_BASE, ROCX_DICTS_COMMIT, ROCX_DICTS_RAW_BASE);
    Ok(())
}

/// Decodes raw Hunspell `.aff` or `.dic` bytes into UTF-8 while enforcing `max_bytes`,
/// supporting UTF-8 as well as legacy `ISO8859-*` / `KOI8-R` encodings declared via `SET`.
pub fn decode_hunspell_bytes(raw: &[u8], max_bytes: usize) -> Result<String, ProofError> {
    if raw.len() > max_bytes {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "Hunspell file size {} bytes exceeds limit ({max_bytes})",
            raw.len()
        )));
    }

    let trimmed_bom = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    if let Ok(utf8) = std::str::from_utf8(trimmed_bom) {
        return Ok(utf8.to_owned());
    }

    if let Some(encoding) = detect_hunspell_set_encoding(trimmed_bom) {
        let (cow, _, _) = encoding.decode(trimmed_bom);
        let decoded = cow.into_owned();
        if decoded.len() > max_bytes {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "decoded Hunspell file size {} bytes exceeds limit ({max_bytes})",
                decoded.len()
            )));
        }
        return Ok(decoded);
    }

    Err(ProofError::InvalidDictionary(
        "Hunspell file is not valid UTF-8 and declares no supported legacy SET encoding".to_owned(),
    ))
}

fn detect_hunspell_set_encoding(bytes: &[u8]) -> Option<&'static encoding_rs::Encoding> {
    for raw_line in bytes.split(|&b| b == b'\n').take(32) {
        let Ok(line) = std::str::from_utf8(raw_line) else {
            continue;
        };
        let upper = line.trim().to_ascii_uppercase();
        if let Some(enc_name) = upper.strip_prefix("SET ") {
            let token = enc_name.trim();
            if token.starts_with("ISO8859-15") || token.starts_with("ISO-8859-15") {
                return Some(encoding_rs::ISO_8859_15);
            }
            if token.starts_with("ISO8859-2") || token.starts_with("ISO-8859-2") {
                return Some(encoding_rs::ISO_8859_2);
            }
            if token.starts_with("ISO8859-1") || token.starts_with("ISO-8859-1") {
                return Some(encoding_rs::WINDOWS_1252);
            }
            if token == "KOI8-R" {
                return Some(encoding_rs::KOI8_R);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{
        EXTENDED_PACK_CATALOG, PackFileRole, PackKind, ROCX_DICTS_COMMIT,
        catalog_language_display_name, decode_hunspell_bytes, find_catalog_pack,
        validate_catalog_url,
    };
    use crate::{ProofError, parse_strict_bcp47_tag};

    fn assert_catalog_file_valid(file: &crate::DownloadablePackFile) {
        validate_catalog_url(file.url).expect("catalog URL must validate");
        assert!(
            file.url.contains("8cfea406b505e4d7df52d5a19bce525df98c54ab")
                || file.url.contains("79195b017e6d70151337856c59e7d13d311d6630")
                || file.url.contains(ROCX_DICTS_COMMIT),
            "catalog URL `{}` must be pinned to a commit SHA",
            file.url
        );
        assert_eq!(file.sha256.len(), 64);
        assert!(
            file.sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "catalog sha256 for `{}` must be lowercase hex",
            file.url
        );
    }

    fn assert_catalog_spec_valid(spec: &crate::DownloadablePackSpec) {
        assert!(!spec.display_name.trim().is_empty());
        assert!(!spec.license.trim().is_empty());
        assert!(!spec.upstream.trim().is_empty());
        assert!(spec.approx_size_kb > 0);
        let parsed_tag =
            parse_strict_bcp47_tag(spec.language).expect("catalog language tag must be valid");
        assert_eq!(parsed_tag.as_str(), spec.language);

        match spec.kind {
            PackKind::Dictionary => {
                assert_eq!(spec.files.len(), 2);
                assert!(spec.files.iter().any(|f| f.role == PackFileRole::Aff));
                assert!(spec.files.iter().any(|f| f.role == PackFileRole::Dic));
                assert!(spec.members.is_empty());
            }
            PackKind::DictionaryBundle => {
                assert_eq!(spec.files.len(), 1);
                assert_eq!(spec.files[0].role, PackFileRole::BundleZip);
                assert!(!spec.members.is_empty());
                let mut seen_members = BTreeSet::new();
                for member in spec.members {
                    assert!(seen_members.insert(member.language));
                    assert!(!member.display_name.trim().is_empty());
                    let parsed = parse_strict_bcp47_tag(member.language)
                        .expect("bundle member language tag must be valid");
                    assert_eq!(parsed.as_str(), member.language);
                }
            }
            PackKind::Thesaurus => {
                assert_eq!(spec.files.len(), 1);
                assert_eq!(spec.files[0].role, PackFileRole::ThesaurusDat);
                assert!(spec.members.is_empty());
            }
        }
        for file in spec.files {
            assert_catalog_file_valid(file);
        }
    }

    #[test]
    fn extended_catalog_entries_have_unique_ids_valid_tags_and_pinned_urls() {
        assert_eq!(EXTENDED_PACK_CATALOG.len(), 25);
        let mut seen_ids = BTreeSet::new();
        for spec in EXTENDED_PACK_CATALOG {
            assert!(
                seen_ids.insert(spec.id),
                "duplicate catalog id `{}`",
                spec.id
            );
            assert_catalog_spec_valid(spec);
        }

        assert!(find_catalog_pack("dict-de-DE").is_some());
        assert!(find_catalog_pack("dict-ko-KR").is_some());
        assert!(find_catalog_pack("pack-br-indigenous").is_some());
        assert!(find_catalog_pack("pack-na-indigenous").is_some());
        assert!(find_catalog_pack("thes-de").is_some());
        assert!(find_catalog_pack("does-not-exist").is_none());
        assert_eq!(catalog_language_display_name("pt-BR"), Some("Português (Brasil)"));
        assert_eq!(catalog_language_display_name("ko-KR"), Some("한국어"));
        assert_eq!(catalog_language_display_name("yrl-BR"), Some("Nheengatu"));
        assert_eq!(catalog_language_display_name("gug"), Some("Guaraní"));
        assert_eq!(catalog_language_display_name("nv-US"), Some("Navajo"));
        assert_eq!(catalog_language_display_name("chr-US"), Some("Cherokee"));
        assert_eq!(catalog_language_display_name("iu-CA"), Some("Inuktitut"));
        assert_eq!(catalog_language_display_name("quc-GT"), Some("K'iche'"));
        assert_eq!(catalog_language_display_name("xx-XX"), None);
    }

    #[test]
    fn validate_catalog_url_rejects_untrusted_and_malformed_urls() {
        validate_catalog_url(
            "https://raw.githubusercontent.com/wooorm/dictionaries/8cfea406b505e4d7df52d5a19bce525df98c54ab/dictionaries/de/index.aff",
        )
        .expect("trusted URL allowed");

        for bad in [
            "http://raw.githubusercontent.com/a/b/c",
            "https://example.com/a/b",
            "https://raw.githubusercontent.com/",
            "https://raw.githubusercontent.com/user@evil.com/a",
            "https://raw.githubusercontent.com/a/../b",
            "https://raw.githubusercontent.com/a\\b",
            "https://raw.githubusercontent.com/a b",
            "https://raw.githubusercontent.com/a\nb",
            "https://raw.githubusercontent.com/a#frag",
        ] {
            assert!(
                matches!(
                    validate_catalog_url(bad),
                    Err(ProofError::InvalidDictionary(_))
                ),
                "expected rejection for `{bad}`"
            );
        }
    }

    #[test]
    fn decode_hunspell_bytes_supports_utf8_bom_legacy_set_and_limits() {
        let utf8 = decode_hunspell_bytes("\u{FEFF}SET UTF-8\n1\nhello\n".as_bytes(), 1024)
            .expect("UTF-8 BOM decoded");
        assert!(utf8.starts_with("SET UTF-8"));

        let iso1 = decode_hunspell_bytes(b"SET ISO8859-1\n1\ncaf\xE9\n", 1024)
            .expect("ISO8859-1 decoded");
        assert!(iso1.contains("café"));

        let iso2 = decode_hunspell_bytes(b"SET ISO8859-2\n1\n\xB3\n", 1024)
            .expect("ISO8859-2 decoded");
        assert!(iso2.contains('ł'));

        assert!(matches!(
            decode_hunspell_bytes(&[0xFF, 0xFE, 0xFD], 1024),
            Err(ProofError::InvalidDictionary(_))
        ));
        assert!(matches!(
            decode_hunspell_bytes(b"12345", 4),
            Err(ProofError::ResourceLimitExceeded(_))
        ));
    }
}
