//! Conservative family matches from Microsoft's Windows font list and Noto's script names.
//! https://learn.microsoft.com/en-us/typography/fonts/windows_11_font_list
use rocx_store::{OoxmlElement, OoxmlNode, OoxmlPackage};
use std::collections::HashSet;
use unicode_script::{Script, UnicodeScript};

fn designed_script(name: &str) -> Option<Script> {
    use Script::*;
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
        | "osaka" => Hiragana,
        "malgun gothic"
        | "gulim"
        | "gulimche"
        | "batang"
        | "batangche"
        | "dotum"
        | "dotumche"
        | "gungsuh"
        | "gungsuhche"
        | "apple sd gothic neo" => Hangul,
        "microsoft yahei" | "microsoft jhenghei" | "simsun" | "simsun-extb" | "nsimsun"
        | "simhei" | "kaiti" | "fangsong" | "mingliu" | "pmingliu" | "mingliu-extb"
        | "pmingliu-extb" | "dfkai-sb" | "pingfang sc" | "pingfang tc" | "pingfang hk" => Han,
        "traditional arabic" | "arabic typesetting" | "simplified arabic" | "andalus"
        | "sakkal majalla" | "urdu typesetting" => Arabic,
        "david" | "frankruehl" | "miriam" | "aharoni" => Hebrew,
        "mangal" | "kokila" | "utsaah" | "aparajita" => Devanagari,
        "vrinda" | "shonar bangla" => Bengali,
        "latha" | "vijaya" => Tamil,
        "dokchampa" => Lao,
        "angsana new" | "leelawadee" | "cordia new" => Thai,
        "microsoft himalaya" => Tibetan,
        "mongolian baiti" => Mongolian,
        "myanmar text" => Myanmar,
        "khmer" | "daunpenh" | "moolboran" => Khmer,
        "ethiopia jiret" | "nyala" => Ethiopic,
        _ if name.starts_with("noto ") || name.starts_with("source han ") => {
            match name.split_whitespace().last()? {
                "jp" | "japanese" => Hiragana,
                "kr" | "korean" => Hangul,
                "sc" | "tc" | "hk" => Han,
                script => Script::from_full_name(&format!(
                    "{}{}",
                    script.get(..1)?.to_ascii_uppercase(),
                    script.get(1..)?
                ))?,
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
        use Script::*;
        let lang = tag.split(['-', '_']).next().unwrap_or_default();
        let script = match lang.to_ascii_lowercase().as_str() {
            "ja" => Hiragana,
            "zh" | "yue" => {
                self.chinese = true;
                Han
            }
            "ko" => Hangul,
            "ar" | "fa" | "ur" | "ps" => Arabic,
            "he" | "yi" => Hebrew,
            "hi" | "mr" | "ne" | "sa" => Devanagari,
            "bn" => Bengali,
            "ta" => Tamil,
            "th" => Thai,
            "lo" => Lao,
            "km" => Khmer,
            "bo" => Tibetan,
            "my" => Myanmar,
            "am" => Ethiopic,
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
                    self.scripts.extend(
                        t.value
                            .chars()
                            .filter(|c| !c.is_ascii())
                            .map(|c| c.script()),
                    );
                }
                _ => {}
            }
        }
        Some(())
    }

    fn accepts(&self, name: &str) -> bool {
        use Script::*;
        let has = |s| self.scripts.contains(&s);
        let japanese = has(Hiragana) || has(Katakana);
        match designed_script(name) {
            None => true,
            Some(Hiragana) => japanese || (has(Han) && !self.chinese && !has(Hangul)),
            Some(Han) => self.chinese || has(Bopomofo) || (has(Han) && !japanese && !has(Hangul)),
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
