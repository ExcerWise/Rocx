#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use rocx_proof::{HunspellDictionary, MAX_DICTIONARY_BYTES};

/// Orthography profile selecting `.aff` `WORDCHARS`, `ICONV`, and `MAP` rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AffixProfile {
    /// Brazilian / Tupian / Macro-Jê orthography (nasal vowels, `g̃`, optional `ʔ`).
    TupianMacroJe { include_saltillo_wordchar: bool },
    /// North American Latin orthography (glottal apostrophes, combining tone/ogonek/macron/underbar, optional `ʔ`/`:`).
    NorthAmericanLatin {
        include_saltillo_wordchar: bool,
        include_medial_colon: bool,
    },
    /// Non-Latin scripts (Cherokee syllabary, Unified Canadian Aboriginal Syllabics).
    NonLatinScript,
}

/// Generated Hunspell `.aff` + `.dic` payload validated through `rocx-proof`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedHunspell {
    pub aff: String,
    pub dic: String,
    pub word_count: usize,
}

/// Builds a UTF-8 Hunspell `.aff` and `.dic` pair from `words` and validates it via `spellbook`.
pub fn build_and_validate_hunspell(
    words: &BTreeSet<String>,
    include_saltillo_wordchar: bool,
    sample_checks: &[&str],
) -> Result<GeneratedHunspell, String> {
    build_and_validate_hunspell_profile(
        words,
        AffixProfile::TupianMacroJe {
            include_saltillo_wordchar,
        },
        sample_checks,
    )
}

/// Builds a UTF-8 Hunspell `.aff` and `.dic` pair using the given [`AffixProfile`].
pub fn build_and_validate_hunspell_profile(
    words: &BTreeSet<String>,
    profile: AffixProfile,
    sample_checks: &[&str],
) -> Result<GeneratedHunspell, String> {
    if words.is_empty() {
        return Err("cannot generate empty Hunspell dictionary".to_owned());
    }

    let dic = build_dic_payload(words);
    let aff = build_aff_payload(words, profile);
    validate_hunspell_pair(&aff, &dic, words.len(), sample_checks)?;

    Ok(GeneratedHunspell {
        aff,
        dic,
        word_count: words.len(),
    })
}

/// Normalizes an upstream `.aff` / `.dic` pair (such as LibreOffice `gug`) and validates it.
pub fn validate_upstream_hunspell(
    aff: &str,
    dic: &str,
    sample_checks: &[&str],
) -> Result<GeneratedHunspell, String> {
    let norm_aff = aff.replace("\r\n", "\n");
    let norm_dic = normalize_upstream_dic_header(dic);
    let dict = HunspellDictionary::from_aff_dic_bytes(&norm_aff, &norm_dic)
        .map_err(|e| format!("upstream Hunspell parse failed: {e}"))?;
    verify_samples(&dict, sample_checks)?;
    Ok(GeneratedHunspell {
        aff: norm_aff,
        dic: norm_dic,
        word_count: dict.word_count(),
    })
}

fn normalize_upstream_dic_header(dic: &str) -> String {
    let normalized = dic.replace("\r\n", "\n");
    let mut lines = normalized.lines();
    let Some(first) = lines.next() else {
        return normalized;
    };
    let rest: Vec<&str> = lines.collect();
    if let Some(count_tok) = first.split_whitespace().next()
        && count_tok.parse::<usize>().is_ok()
    {
        let mut out = String::with_capacity(normalized.len());
        out.push_str(count_tok);
        out.push('\n');
        for line in rest {
            out.push_str(line);
            out.push('\n');
        }
        return out;
    }
    normalized
}

fn build_dic_payload(words: &BTreeSet<String>) -> String {
    let mut out = String::new();
    out.push_str(&words.len().to_string());
    out.push('\n');
    for w in words {
        out.push_str(w);
        out.push('\n');
    }
    out
}

fn build_aff_payload(words: &BTreeSet<String>, profile: AffixProfile) -> String {
    let try_chars = compute_try_chars(words);
    let mut aff = String::new();
    aff.push_str("SET UTF-8\n");
    aff.push_str(&format!("TRY {try_chars}\n"));

    match profile {
        AffixProfile::TupianMacroJe {
            include_saltillo_wordchar,
        } => append_tupian_aff_rules(&mut aff, include_saltillo_wordchar),
        AffixProfile::NorthAmericanLatin {
            include_saltillo_wordchar,
            include_medial_colon,
        } => append_na_latin_aff_rules(&mut aff, include_saltillo_wordchar, include_medial_colon),
        AffixProfile::NonLatinScript => {}
    }
    aff
}

fn append_tupian_aff_rules(aff: &mut String, include_saltillo_wordchar: bool) {
    let mut wordchars = String::from("'-’ʼꞌ\u{0303}");
    if include_saltillo_wordchar {
        wordchars.push('ʔ');
    }
    aff.push_str(&format!("WORDCHARS {wordchars}\n\n"));
    aff.push_str("ICONV 9\n");
    aff.push_str("ICONV ’ '\n");
    aff.push_str("ICONV ʼ '\n");
    aff.push_str("ICONV ꞌ '\n");
    aff.push_str("ICONV a\u{0303} ã\n");
    aff.push_str("ICONV e\u{0303} ẽ\n");
    aff.push_str("ICONV i\u{0303} ĩ\n");
    aff.push_str("ICONV o\u{0303} õ\n");
    aff.push_str("ICONV u\u{0303} ũ\n");
    aff.push_str("ICONV y\u{0303} ỹ\n\n");
    aff.push_str("MAP 7\n");
    aff.push_str("MAP aáãAÁÃ\n");
    aff.push_str("MAP eéẽEÉẼ\n");
    aff.push_str("MAP iíĩIÍĨ\n");
    aff.push_str("MAP gg̃GG̃\n");
    aff.push_str("MAP oóõOÓÕ\n");
    aff.push_str("MAP uúũUÚŨ\n");
    aff.push_str("MAP yýỹYÝỸ\n");
}

fn append_na_latin_aff_rules(
    aff: &mut String,
    include_saltillo_wordchar: bool,
    include_medial_colon: bool,
) {
    let mut wordchars =
        String::from("'-’ʼꞌ\u{0301}\u{0303}\u{0304}\u{030C}\u{0313}\u{0323}\u{0328}\u{0331}");
    if include_saltillo_wordchar {
        wordchars.push_str("ʔɁɂ");
    }
    if include_medial_colon {
        wordchars.push_str(":\u{A789}");
    }
    aff.push_str(&format!("WORDCHARS {wordchars}\n\n"));
    let iconv_count = if include_medial_colon { 4 } else { 3 };
    aff.push_str(&format!("ICONV {iconv_count}\n"));
    aff.push_str("ICONV ’ '\n");
    aff.push_str("ICONV ʼ '\n");
    aff.push_str("ICONV ꞌ '\n");
    if include_medial_colon {
        aff.push_str("ICONV \u{A789} :\n");
    }
}

fn compute_try_chars(words: &BTreeSet<String>) -> String {
    let mut counts: BTreeMap<char, usize> = BTreeMap::new();
    for word in words {
        for ch in word.chars() {
            if ch.is_alphabetic() {
                *counts.entry(ch).or_insert(0) += 1;
            }
        }
    }
    let mut pairs: Vec<(char, usize)> = counts.into_iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    pairs.into_iter().map(|(ch, _)| ch).collect()
}

fn validate_hunspell_pair(
    aff: &str,
    dic: &str,
    expected_words: usize,
    sample_checks: &[&str],
) -> Result<(), String> {
    let total = aff.len().saturating_add(dic.len());
    if total > MAX_DICTIONARY_BYTES {
        return Err(format!(
            "dictionary payload {total} bytes exceeds MAX_DICTIONARY_BYTES ({MAX_DICTIONARY_BYTES})"
        ));
    }
    let dict = HunspellDictionary::from_aff_dic_bytes(aff, dic)
        .map_err(|e| format!("Hunspell validation failed: {e}"))?;
    if dict.word_count() != expected_words {
        return Err(format!(
            "word_count mismatch: expected {expected_words}, got {}",
            dict.word_count()
        ));
    }
    verify_samples(&dict, sample_checks)
}

fn verify_samples(dict: &HunspellDictionary, sample_checks: &[&str]) -> Result<(), String> {
    use rocx_proof::DictionaryProvider;
    for sample in sample_checks {
        if !dict.check(sample) {
            return Err(format!("sample word `{sample}` failed Hunspell check"));
        }
    }
    if dict.check("xzqvwnonsenseword123") {
        return Err("nonsense probe unexpectedly accepted".to_owned());
    }
    Ok(())
}
