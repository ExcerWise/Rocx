//! Conservative family matches from Microsoft's Windows font list and Noto's script names.
//! https://learn.microsoft.com/en-us/typography/fonts/windows_11_font_list
use icu_properties::props::Script;
use icu_properties::{CodePointMapData, PropertyParser};
use rocx_store::{OoxmlElement, OoxmlNode, OoxmlPackage};
use std::collections::HashSet;

fn designed_script(name: &str) -> Option<Script> {
    let lower = name.trim_start_matches('@').to_ascii_lowercase();
    let name = lower.strip_suffix(" ui").unwrap_or(&lower);
    Some(match name {
        "yu gothic"
        | "yu mincho"
        | "meiryo"
        | "ms gothic"
        | "ms pgothic"
        | "ms mincho"
        | "ms pmincho"
        | "ms ui gothic"
        | "hiragino sans"
        | "hiragino kaku gothic pro"
        | "hiragino mincho pro"
        | "hiragino kaku gothic pron"
        | "hiragino mincho pron"
        | "osaka" => Script::Hiragana,
        "malgun gothic"
        | "gulim"
        | "gulimche"
        | "batang"
        | "batangche"
        | "dotum"
        | "dotumche"
        | "gungsuh"
        | "gungsuhche"
        | "apple sd gothic neo" => Script::Hangul,
        "microsoft yahei" | "microsoft jhenghei" | "simsun" | "simsun-extb" | "nsimsun"
        | "simhei" | "kaiti" | "fangsong" | "mingliu" | "pmingliu" | "mingliu-extb"
        | "pmingliu-extb" | "dfkai-sb" | "pingfang sc" | "pingfang tc" | "pingfang hk" => {
            Script::Han
        }
        "traditional arabic" | "arabic typesetting" | "simplified arabic" | "andalus"
        | "sakkal majalla" | "urdu typesetting" => Script::Arabic,
        "david" | "frankruehl" | "miriam" | "aharoni" => Script::Hebrew,
        "mangal" | "kokila" | "utsaah" | "aparajita" => Script::Devanagari,
        "vrinda" | "shonar bangla" => Script::Bengali,
        "latha" | "vijaya" => Script::Tamil,
        "dokchampa" => Script::Lao,
        "angsana new" | "leelawadee" | "cordia new" => Script::Thai,
        "microsoft himalaya" => Script::Tibetan,
        "mongolian baiti" => Script::Mongolian,
        "myanmar text" => Script::Myanmar,
        "khmer" | "daunpenh" | "moolboran" => Script::Khmer,
        "ethiopia jiret" | "nyala" => Script::Ethiopic,
        _ if name.starts_with("noto ") || name.starts_with("source han ") => {
            match name.split_whitespace().last()? {
                "jp" | "japanese" => Script::Hiragana,
                "kr" | "korean" => Script::Hangul,
                "sc" | "tc" | "hk" => Script::Han,
                script => PropertyParser::<Script>::new().get_loose(script)?,
            }
        }
        _ => return None,
    })
}

#[derive(Default)]
struct Languages {
    scripts: HashSet<Script>,
    chinese: bool,
}

impl Languages {
    fn tag(&mut self, tag: &str) {
        let lang = tag.split(['-', '_']).next().unwrap_or_default();
        let script = match lang.to_ascii_lowercase().as_str() {
            "ja" => Script::Hiragana,
            "zh" | "yue" => {
                self.chinese = true;
                Script::Han
            }
            "ko" => Script::Hangul,
            "ar" | "fa" | "ur" | "ps" => Script::Arabic,
            "he" | "yi" => Script::Hebrew,
            "hi" | "mr" | "ne" | "sa" => Script::Devanagari,
            "bn" => Script::Bengali,
            "ta" => Script::Tamil,
            "th" => Script::Thai,
            "lo" => Script::Lao,
            "km" => Script::Khmer,
            "bo" => Script::Tibetan,
            "my" => Script::Myanmar,
            "am" => Script::Ethiopic,
            _ => return,
        };
        self.scripts.insert(script);
    }

    fn scan(&mut self, el: &OoxmlElement, budget: &mut usize, depth: usize) -> Option<()> {
        if depth > 128 {
            return None;
        }
        *budget = budget.checked_sub(1)?;
        if el.is_wml("lang") {
            for attr in ["val", "eastAsia", "bidi"] {
                if let Some(tag) = el.wml_attr(attr) {
                    self.tag(tag);
                }
            }
        }
        for child in &el.children {
            match child {
                OoxmlNode::Element(e) => self.scan(e, budget, depth + 1)?,
                OoxmlNode::Text(t) if el.is_wml("t") => {
                    *budget = budget.checked_sub(t.value.len() / 16)?;
                    if t.value.is_ascii() {
                        continue;
                    }
                    let script_map = CodePointMapData::<Script>::new();
                    self.scripts.extend(
                        t.value
                            .chars()
                            .filter(|c| !c.is_ascii())
                            .map(|c| script_map.get(c)),
                    );
                }
                _ => {}
            }
        }
        Some(())
    }

    fn accepts(&self, name: &str) -> bool {
        let has = |s| self.scripts.contains(&s);
        let japanese = has(Script::Hiragana) || has(Script::Katakana);
        match designed_script(name) {
            None => true,
            Some(Script::Hiragana) => {
                japanese || (has(Script::Han) && !self.chinese && !has(Script::Hangul))
            }
            Some(Script::Han) => {
                self.chinese
                    || has(Script::Bopomofo)
                    || (has(Script::Han) && !japanese && !has(Script::Hangul))
            }
            Some(script) => has(script),
        }
    }
}

pub(super) fn filter_families(pkg: &OoxmlPackage, families: &mut Vec<String>, declared: &[String]) {
    let mut languages = Languages::default();
    // Bound work on the UI thread per revision. Incomplete evidence must never hide fonts.
    let mut budget = 50_000;
    for part in pkg.parts().values() {
        if [
            "document",
            "hdr",
            "ftr",
            "footnotes",
            "endnotes",
            "comments",
        ]
        .iter()
        .any(|tag| part.root.is_wml(tag))
            && languages.scan(&part.root, &mut budget, 0).is_none()
        {
            return;
        }
    }
    families.retain(|name| {
        languages.accepts(name) || declared.iter().any(|d| d.eq_ignore_ascii_case(name))
    });
}

#[cfg(test)]
mod tests;
