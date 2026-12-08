use std::ops::Range;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use unicode_bidi::{BidiInfo, Level};
use unicode_script::Script;

const DEFAULT_FALLBACK_FAMILY: &str = "Calibri";

/// ECMA-376 §17.3.2.26 (`w:rFonts`) run font slot classification.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WordFontSlot {
    /// Basic ASCII characters (`U+0000..=U+007F`).
    Ascii,
    /// Non-ASCII characters routed to `w:hAnsi`.
    HighAnsi,
    /// East Asian ideographs, kana, hangul, and CJK punctuation routed to `w:eastAsia`.
    EastAsia,
    /// Complex-script / RTL runs routed to `w:cs`.
    ComplexScript,
}

/// OOXML `<w:rFonts>` slot specification for font family selection and fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FontFallbackSpec<'a> {
    /// Font family for ASCII characters (`w:ascii`).
    pub ascii: Option<&'a str>,
    /// Font family for High ANSI characters (`w:hAnsi`).
    pub h_ansi: Option<&'a str>,
    /// Font family for East Asian characters (`w:eastAsia`).
    pub east_asia: Option<&'a str>,
    /// Font family for Complex Script characters (`w:cs`).
    pub cs: Option<&'a str>,
    /// Font slot hint (`w:hint`: `"default"`, `"eastAsia"`, `"cs"`).
    pub hint: Option<&'a str>,
}

impl<'a> FontFallbackSpec<'a> {
    /// Resolves the primary font family name for `slot` following ECMA-376 §17.3.2.26 fallback.
    #[must_use]
    pub fn family_for_slot(&self, slot: WordFontSlot) -> &'a str {
        for candidate in self.slot_order(slot) {
            if let Some(name) = candidate.map(str::trim).filter(|s| !s.is_empty()) {
                return name;
            }
        }
        DEFAULT_FALLBACK_FAMILY
    }

    /// Returns ordered, deduplicated non-empty candidate family names starting with `primary`.
    #[must_use]
    pub fn candidate_families(&self, primary: WordFontSlot) -> Vec<&'a str> {
        let mut out = Vec::with_capacity(4);
        for candidate in self.slot_order(primary) {
            if let Some(name) = candidate.map(str::trim).filter(|s| !s.is_empty())
                && !out
                    .iter()
                    .any(|existing: &&str| existing.eq_ignore_ascii_case(name))
            {
                out.push(name);
            }
        }
        out
    }

    /// Selects the primary [`WordFontSlot`] for a shaped run given its script and direction.
    #[must_use]
    pub fn primary_slot(&self, script: Script, is_rtl: bool) -> WordFontSlot {
        if is_rtl || is_complex_script(script) {
            return WordFontSlot::ComplexScript;
        }
        if is_east_asian_script(script) {
            return WordFontSlot::EastAsia;
        }
        if matches!(script, Script::Common | Script::Inherited | Script::Unknown) {
            if hint_is_east_asia(self.hint) {
                return WordFontSlot::EastAsia;
            }
            if hint_is_cs(self.hint) {
                return WordFontSlot::ComplexScript;
            }
            if self.h_ansi.is_some() && self.ascii.is_none() {
                return WordFontSlot::HighAnsi;
            }
            return WordFontSlot::Ascii;
        }
        if script == Script::Latin && self.ascii.is_some() {
            WordFontSlot::Ascii
        } else if self.h_ansi.is_some() {
            WordFontSlot::HighAnsi
        } else {
            WordFontSlot::Ascii
        }
    }

    /// Selects the effective [`WordFontSlot`] for `text` using the same character-level
    /// classification rules as [`segment_paragraph_runs`].
    pub(crate) fn effective_slot_for_run(
        &self,
        text: &str,
        script: Script,
        is_rtl: bool,
    ) -> WordFontSlot {
        let bidi_level = u8::from(is_rtl);
        let mut fallback_ch: Option<char> = None;
        for ch in text.chars() {
            if fallback_ch.is_none() {
                fallback_ch = Some(ch);
            }
            let raw = Script::from(ch);
            if raw != Script::Inherited {
                let effective_script = if matches!(raw, Script::Common | Script::Unknown)
                    && !matches!(script, Script::Common | Script::Inherited | Script::Unknown)
                {
                    script
                } else {
                    raw
                };
                return classify_char_slot(ch, effective_script, bidi_level, self.hint);
            }
        }
        if let Some(ch) = fallback_ch {
            return classify_char_slot(ch, script, bidi_level, self.hint);
        }
        self.primary_slot(script, is_rtl)
    }

    const fn slot_order(&self, slot: WordFontSlot) -> [Option<&'a str>; 4] {
        match slot {
            WordFontSlot::Ascii => [self.ascii, self.h_ansi, self.cs, self.east_asia],
            WordFontSlot::HighAnsi => [self.h_ansi, self.ascii, self.east_asia, self.cs],
            WordFontSlot::EastAsia => [self.east_asia, self.h_ansi, self.ascii, self.cs],
            WordFontSlot::ComplexScript => [self.cs, self.h_ansi, self.ascii, self.east_asia],
        }
    }
}

/// Homogeneous BiDi, script, and Word font-slot run within a paragraph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptRun {
    /// UTF-8 byte range in the source paragraph string.
    pub byte_range: Range<usize>,
    /// Starting UTF-16 code-unit offset in the source paragraph string.
    pub utf16_start: u32,
    /// Length in UTF-16 code units.
    pub utf16_len: u32,
    /// Unicode BiDi embedding level (`even` = LTR, `odd` = RTL).
    pub bidi_level: u8,
    /// Resolved Unicode script for shaping.
    pub script: Script,
    /// ECMA-376 `w:rFonts` slot selected for this run.
    pub slot: WordFontSlot,
    /// Resolved font family name for `slot`.
    pub resolved_family: Arc<str>,
}

/// Segments `text` deterministically by BiDi embedding level, Unicode script, and ECMA-376 font
/// slot (`Ascii`, `HighAnsi`, `EastAsia`, `ComplexScript`) in strictly `O(n)` time.
#[must_use]
pub fn segment_paragraph_runs(
    text: &str,
    para_rtl: bool,
    font_spec: &FontFallbackSpec<'_>,
) -> Vec<ScriptRun> {
    if text.is_empty() {
        return Vec::new();
    }

    let default_level = Some(if para_rtl { Level::rtl() } else { Level::ltr() });
    let bidi = BidiInfo::new(text, default_level);
    let lookahead_rev = compute_next_strong_scripts(text, &bidi.levels);

    let mut runs: Vec<ScriptRun> = Vec::new();
    let mut active_by_level: Option<(u8, Script, WordFontSlot)> = None;
    let mut utf16_cursor: u32 = 0;

    for (char_idx, (byte_idx, ch)) in text.char_indices().enumerate() {
        let level = bidi.levels[byte_idx].number();
        let raw_script = Script::from(ch);
        let next_strong = lookahead_rev[lookahead_rev.len() - 1 - char_idx];

        let prev_in_level = active_by_level.filter(|(lvl, _, _)| *lvl == level);
        let last_in_level = runs
            .last()
            .filter(|run| run.bidi_level == level)
            .map(|run| (run.script, run.slot));

        let (script, slot) = resolve_char_script_and_slot(
            ch,
            raw_script,
            &ScriptStepCtx {
                bidi_level: level,
                hint: font_spec.hint,
                prev_in_level: prev_in_level.map(|(_, s, sl)| (s, sl)),
                last_in_level,
                next_strong,
            },
        );

        let char_utf16 = ch.len_utf16() as u32;
        let char_end = byte_idx + ch.len_utf8();

        if (raw_script != Script::Inherited
            && raw_script != Script::Common
            && raw_script != Script::Unknown)
            || active_by_level.is_none_or(|(lvl, _, _)| lvl != level)
        {
            active_by_level = Some((level, script, slot));
        }

        append_or_merge_run(
            &mut runs,
            font_spec,
            RunCharStep {
                byte_range: byte_idx..char_end,
                utf16_start: utf16_cursor,
                utf16_len: char_utf16,
                bidi_level: level,
                script,
                slot,
            },
        );

        utf16_cursor = utf16_cursor.saturating_add(char_utf16);
    }

    runs
}

fn compute_next_strong_scripts(text: &str, levels: &[Level]) -> Vec<Option<Script>> {
    let mut out_rev = Vec::new();
    let mut next_strong: Option<(u8, Script)> = None;
    for (byte_idx, ch) in text.char_indices().rev() {
        let level = levels[byte_idx].number();
        if next_strong.is_some_and(|(lvl, _)| lvl != level) {
            next_strong = None;
        }
        out_rev.push(next_strong.map(|(_, script)| script));
        let raw_script = Script::from(ch);
        if !matches!(
            raw_script,
            Script::Common | Script::Inherited | Script::Unknown
        ) {
            next_strong = Some((level, raw_script));
        }
    }
    out_rev
}

struct RunCharStep {
    byte_range: Range<usize>,
    utf16_start: u32,
    utf16_len: u32,
    bidi_level: u8,
    script: Script,
    slot: WordFontSlot,
}

fn append_or_merge_run(
    runs: &mut Vec<ScriptRun>,
    font_spec: &FontFallbackSpec<'_>,
    step: RunCharStep,
) {
    if let Some(last) = runs.last_mut()
        && last.bidi_level == step.bidi_level
        && last.script == step.script
        && last.slot == step.slot
        && last.byte_range.end == step.byte_range.start
    {
        last.byte_range.end = step.byte_range.end;
        last.utf16_len = last.utf16_len.saturating_add(step.utf16_len);
        return;
    }

    let resolved_family: Arc<str> = Arc::from(font_spec.family_for_slot(step.slot));
    runs.push(ScriptRun {
        byte_range: step.byte_range,
        utf16_start: step.utf16_start,
        utf16_len: step.utf16_len,
        bidi_level: step.bidi_level,
        script: step.script,
        slot: step.slot,
        resolved_family,
    });
}

struct ScriptStepCtx<'a> {
    bidi_level: u8,
    hint: Option<&'a str>,
    prev_in_level: Option<(Script, WordFontSlot)>,
    last_in_level: Option<(Script, WordFontSlot)>,
    next_strong: Option<Script>,
}

fn resolve_char_script_and_slot(
    ch: char,
    raw_script: Script,
    ctx: &ScriptStepCtx<'_>,
) -> (Script, WordFontSlot) {
    if raw_script == Script::Inherited {
        if let Some((last_script, last_slot)) = ctx.last_in_level {
            return (last_script, last_slot);
        }
        return default_script_and_slot(ch, ctx.bidi_level, ctx.hint);
    }

    let slot = classify_char_slot(ch, raw_script, ctx.bidi_level, ctx.hint);
    if raw_script != Script::Common && raw_script != Script::Unknown {
        return (raw_script, slot);
    }

    let prev_script = ctx.prev_in_level.map(|(s, _)| s);
    let resolved_script = match slot {
        WordFontSlot::EastAsia => prev_script
            .filter(|s| is_east_asian_script(*s))
            .or_else(|| filter_lookahead(ctx.next_strong, slot))
            .unwrap_or(Script::Han),
        WordFontSlot::ComplexScript => prev_script
            .filter(|s| is_complex_script(*s))
            .or_else(|| filter_lookahead(ctx.next_strong, slot))
            .unwrap_or(Script::Arabic),
        WordFontSlot::Ascii => prev_script
            .filter(|s| {
                !matches!(s, Script::Common | Script::Inherited | Script::Unknown)
                    && !is_east_asian_script(*s)
                    && !is_complex_script(*s)
            })
            .or_else(|| filter_lookahead(ctx.next_strong, slot))
            .unwrap_or(Script::Latin),
        WordFontSlot::HighAnsi => Script::Common,
    };

    (resolved_script, slot)
}

fn default_script_and_slot(ch: char, bidi_level: u8, hint: Option<&str>) -> (Script, WordFontSlot) {
    if bidi_level % 2 == 1 {
        (Script::Arabic, WordFontSlot::ComplexScript)
    } else if hint_is_east_asia(hint) {
        (Script::Han, WordFontSlot::EastAsia)
    } else if ch as u32 <= 0x007F {
        (Script::Latin, WordFontSlot::Ascii)
    } else {
        (Script::Common, WordFontSlot::HighAnsi)
    }
}

fn filter_lookahead(next_strong: Option<Script>, target_slot: WordFontSlot) -> Option<Script> {
    let next_script = next_strong?;
    let matches_slot = match target_slot {
        WordFontSlot::EastAsia => is_east_asian_script(next_script),
        WordFontSlot::ComplexScript => is_complex_script(next_script),
        WordFontSlot::Ascii | WordFontSlot::HighAnsi => {
            !is_east_asian_script(next_script) && !is_complex_script(next_script)
        }
    };
    matches_slot.then_some(next_script)
}

fn classify_char_slot(
    ch: char,
    raw_script: Script,
    bidi_level: u8,
    hint: Option<&str>,
) -> WordFontSlot {
    if is_east_asian_char(ch, raw_script) {
        return WordFontSlot::EastAsia;
    }
    if is_complex_script(raw_script) {
        return WordFontSlot::ComplexScript;
    }
    if ch as u32 <= 0x007F {
        if bidi_level % 2 == 1 && !ch.is_ascii_alphabetic() {
            return WordFontSlot::ComplexScript;
        }
        return WordFontSlot::Ascii;
    }
    if hint_is_east_asia(hint) && matches!(raw_script, Script::Common | Script::Unknown) {
        return WordFontSlot::EastAsia;
    }
    if (hint_is_cs(hint) || bidi_level % 2 == 1)
        && !matches!(raw_script, Script::Latin | Script::Greek | Script::Cyrillic)
    {
        return WordFontSlot::ComplexScript;
    }
    WordFontSlot::HighAnsi
}

fn hint_is_east_asia(hint: Option<&str>) -> bool {
    hint.is_some_and(|h| h.trim().eq_ignore_ascii_case("eastasia"))
}

fn hint_is_cs(hint: Option<&str>) -> bool {
    hint.is_some_and(|h| h.trim().eq_ignore_ascii_case("cs"))
}

fn is_east_asian_script(script: Script) -> bool {
    matches!(
        script,
        Script::Han
            | Script::Hiragana
            | Script::Katakana
            | Script::Hangul
            | Script::Bopomofo
            | Script::Yi
    )
}

fn is_east_asian_char(ch: char, script: Script) -> bool {
    if is_east_asian_script(script) {
        return true;
    }
    let cp = ch as u32;
    matches!(
        cp,
        0x2E80..=0x2FDF
            | 0x2FF0..=0x303F
            | 0x31F0..=0x31FF
            | 0x3200..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE1F
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFFEF
            | 0x20000..=0x3FFFF
    )
}

fn is_complex_script(script: Script) -> bool {
    matches!(
        script,
        Script::Arabic
            | Script::Hebrew
            | Script::Syriac
            | Script::Thaana
            | Script::Nko
            | Script::Samaritan
            | Script::Mandaic
            | Script::Adlam
            | Script::Devanagari
            | Script::Bengali
            | Script::Gurmukhi
            | Script::Gujarati
            | Script::Oriya
            | Script::Tamil
            | Script::Telugu
            | Script::Kannada
            | Script::Malayalam
            | Script::Sinhala
            | Script::Thai
            | Script::Lao
            | Script::Tibetan
            | Script::Myanmar
            | Script::Khmer
            | Script::Mongolian
    )
}

#[cfg(test)]
mod tests {
    use unicode_script::Script;

    use super::{FontFallbackSpec, WordFontSlot, segment_paragraph_runs};

    #[test]
    fn font_fallback_spec_and_script_segmentation_cover_mixed_rtl_cjk_and_empty() {
        let spec = FontFallbackSpec {
            ascii: Some("Calibri"),
            h_ansi: Some("Segoe UI"),
            east_asia: Some("MS Mincho"),
            cs: Some("Arial"),
            hint: Some("eastAsia"),
        };
        assert_eq!(spec.family_for_slot(WordFontSlot::EastAsia), "MS Mincho");
        assert!(FontFallbackSpec::default().family_for_slot(WordFontSlot::Ascii) == "Calibri");
        assert_eq!(
            spec.candidate_families(WordFontSlot::ComplexScript).len(),
            4
        );
        assert_eq!(
            spec.primary_slot(Script::Common, false),
            WordFontSlot::EastAsia
        );
        assert_eq!(
            spec.primary_slot(Script::Arabic, true),
            WordFontSlot::ComplexScript
        );
        assert!(segment_paragraph_runs("", false, &spec).is_empty());

        let runs = segment_paragraph_runs("Hi שלום 中文 12!", false, &spec);
        assert!(runs.len() >= 3);
        assert!(
            runs.iter()
                .any(|r| r.slot == WordFontSlot::ComplexScript && (r.bidi_level & 1) == 1)
        );
        assert!(runs.iter().any(|r| r.slot == WordFontSlot::EastAsia));
        assert_eq!(
            spec.effective_slot_for_run("   ", Script::Common, false),
            WordFontSlot::Ascii
        );
        assert_eq!(
            spec.effective_slot_for_run("\u{2014}", Script::Common, false),
            WordFontSlot::EastAsia
        );
    }
}
