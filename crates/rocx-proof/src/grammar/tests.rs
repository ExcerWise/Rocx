use rocx_contracts::NodeId;

use super::{
    ArticleAnRule, ConfusedWordsRule, MixedCaseWordRule, MultilingualPunctuationRule,
    PassiveVoiceRule, PunctuationSpacingRule, RepeatedPunctuationRule, SentenceCapitalizationRule,
    SubjectVerbCommonRule, TypographyQuotesDashesRule, UnpairedBracketsRule, WordinessRule,
    builtin_rule_metadata,
};
use crate::language::ProofRunInput;
use crate::limits::MAX_SPANS_PER_PARAGRAPH;
use crate::rules::{ProofCategory, ProofRule, ProofSeverity};

fn check_single(rule: &dyn ProofRule, lang: &str, text: &str) -> Vec<crate::ProofSpan> {
    let mut spans = Vec::new();
    rule.check_paragraph(
        NodeId(1),
        &[ProofRunInput {
            text,
            lang: Some(lang),
            no_proof: false,
        }],
        &mut spans,
    );
    spans
}

#[test]
fn metadata_covers_all_fourteen_rules_and_serializes_cleanly() {
    fn assert_serialize<T: serde::Serialize>(_: &T) {}

    let meta = builtin_rule_metadata();
    assert_serialize(&meta);
    assert_eq!(meta.len(), 14);
    assert_eq!(
        meta.iter()
            .filter(|m| m.category == ProofCategory::Grammar)
            .count(),
        8
    );
    assert_eq!(
        meta.iter()
            .filter(|m| m.category == ProofCategory::Style)
            .count(),
        6
    );
    for item in meta {
        assert!(!item.id.is_empty());
        assert!(item.title_key.starts_with("proofing.rules."));
        assert!(item.description_key.starts_with("proofing.rules."));
        if item.category == ProofCategory::Grammar {
            assert_eq!(item.default_severity, ProofSeverity::Warning);
        } else {
            assert_eq!(item.default_severity, ProofSeverity::Suggestion);
        }
    }
}

#[test]
fn article_an_rule_handles_phonetic_exceptions_and_labels() {
    let rule = ArticleAnRule;
    assert_eq!(rule.category(), ProofCategory::Grammar);

    let a_apple = check_single(&rule, "en-US", "a apple");
    assert_eq!(a_apple.len(), 1);
    assert_eq!(a_apple[0].suggestions, vec!["an".to_owned()]);

    let an_book = check_single(&rule, "en-US", "An book");
    assert_eq!(an_book.len(), 1);
    assert_eq!(an_book[0].suggestions, vec!["A".to_owned()]);

    let init_bad = check_single(&rule, "en-US", "a MRI and a HTML and a SQL and an URL");
    assert_eq!(init_bad.len(), 4);

    let valid = check_single(
        &rule,
        "en-US",
        "An hour, an honest heir, an honor, an herb, a university, a uniform, a unique unit, a user, a European, a one-time pass, an MRI, an HTML, an SQL, a URL, Option A allows, Use a or an.",
    );
    assert!(valid.is_empty(), "unexpected false positives: {valid:?}");

    // Non-English text must not trigger English article checks.
    assert!(check_single(&rule, "es-ES", "a otro lugar").is_empty());

    // Alphanumeric initialisms route through initialism phonetics.
    assert!(
        check_single(
            &rule,
            "en-US",
            "an MP3 and an HTML5 and an F1 and an S3 and a U2 and a USB3"
        )
        .is_empty()
    );
    let alnum_bad = check_single(
        &rule,
        "en-US",
        "a MP3 and a HTML5 and a F1 and a S3 and an U2",
    );
    assert_eq!(alnum_bad.len(), 5);
}

#[test]
fn sentence_capitalization_and_unpaired_brackets_edge_cases() {
    let cap = SentenceCapitalizationRule;
    let bad = check_single(&cap, "en-US", "Hello. world! next? last.");
    assert_eq!(bad.len(), 3);
    assert_eq!(bad[0].suggestions, vec!["World".to_owned()]);
    assert_eq!(bad[1].suggestions, vec!["Next".to_owned()]);
    assert_eq!(bad[2].suggestions, vec!["Last".to_owned()]);

    let valid_cap = check_single(
        &cap,
        "en-US",
        "1. item. Dr. smith went to e.g. next\u{00A0}e.g. again i.e. etc. vs. Mr. Mrs. Ms. Prof. Fig. No. 3.14 and... next https://a.b/c.d Hello. iOS works.",
    );
    assert!(valid_cap.is_empty(), "unexpected cap spans: {valid_cap:?}");

    // Surrogate-pair emoji before lowercase sentence start calculates exact UTF-16 offsets.
    let emoji_cap = check_single(&cap, "en-US", "😀 Hi. there");
    assert_eq!(emoji_cap.len(), 1);
    assert_eq!(emoji_cap[0].utf16_start, 7);
    assert_eq!(emoji_cap[0].utf16_end, 12);

    let br = UnpairedBracketsRule;
    assert_eq!(check_single(&br, "en-US", "Hello (world").len(), 1);
    assert_eq!(check_single(&br, "en-US", "Hello world]").len(), 1);
    assert_eq!(check_single(&br, "en-US", "Say \"hello").len(), 1);
    assert_eq!(check_single(&br, "en-US", "([foo)").len(), 1);
    let valid_br = check_single(
        &br,
        "en-US",
        "1) First [0, 1) screen 12\" don't \"ok\" {a} «b» :) (ok)",
    );
    assert!(
        valid_br.is_empty(),
        "unexpected bracket spans: {valid_br:?}"
    );
    assert!(check_single(&br, "de-DE", "»Hallo«").is_empty());
    assert_eq!(check_single(&br, "de-DE", "»Hallo").len(), 1);

    // Parenthesized URLs must not emit false positives for balanced internal parentheses.
    assert!(
            check_single(
                &br,
                "en-US",
                "See https://en.wikipedia.org/wiki/Rust_(programming_language) and (https://en.wikipedia.org/wiki/Rust_(programming_language))."
            )
            .is_empty()
        );
    // Unbalanced external '(' around a plain URL must still be caught when ')' is missing.
    assert_eq!(
        check_single(&br, "en-US", "(see https://example.com").len(),
        1
    );
    // Nested unmatched delimiters inside German »...« guillemets must still be flagged.
    let de_nested = check_single(&br, "de-DE", "»Hallo (Welt«");
    assert_eq!(de_nested.len(), 1);
    assert_eq!(de_nested[0].utf16_start, 7);
    assert_eq!(de_nested[0].utf16_end, 8);
    let de_nested_quote = check_single(&br, "de-DE", "»Hallo \"Welt«");
    assert_eq!(de_nested_quote.len(), 1);
    assert_eq!(de_nested_quote[0].utf16_start, 7);
    assert_eq!(de_nested_quote[0].utf16_end, 8);
    assert!(check_single(&br, "de-DE", "»Hallo (Welt)«").is_empty());
}

#[test]
fn mixed_case_subject_verb_and_confused_words_edge_cases() {
    let mc = MixedCaseWordRule;
    let mc_bad = check_single(&mc, "en-US", "tHE THe hELLO");
    assert_eq!(mc_bad.len(), 3);
    let mc_ok = check_single(
        &mc,
        "en-US",
        "iOS eBay macOS GitHub LaTeX OpenType NASA URLs APIs McDonald",
    );
    assert!(mc_ok.is_empty(), "unexpected mixed case spans: {mc_ok:?}");

    let sv = SubjectVerbCommonRule;
    let sv_bad = check_single(
        &sv,
        "en-US",
        "They was here. We was late. You was right. He were cold. She were sad. It were odd.",
    );
    assert_eq!(sv_bad.len(), 6);
    let sv_ok = check_single(
        &sv,
        "en-US",
        "If he were king. I wish she were here. As though it were true. John and he were late.",
    );
    assert!(sv_ok.is_empty(), "unexpected subject-verb spans: {sv_ok:?}");

    // Sentence boundary right before subject must reset prior-sentence subjunctive triggers.
    let sv_boundary = check_single(&sv, "en-US", "If it rains. He were wrong.");
    assert_eq!(sv_boundary.len(), 1);
    assert_eq!(sv_boundary[0].suggestions, vec!["He was".to_owned()]);

    let cw = ConfusedWordsRule;
    let cw_bad = check_single(
        &cw,
        "en-US",
        "Alot could of should of would of their is their are better then more then less then greater then.",
    );
    assert_eq!(cw_bad.len(), 10);
    assert!(check_single(&cw, "en-US", "He would of course agree.").is_empty());
}

#[test]
fn multilingual_punctuation_and_style_rules_edge_cases() {
    let ml = MultilingualPunctuationRule;
    assert_eq!(check_single(&ml, "fr-FR", "Bonjour! «monde»").len(), 3);
    assert!(check_single(&ml, "fr-FR", "Bonjour ; monde ! « monde » 12:30.").is_empty());
    assert_eq!(check_single(&ml, "es-ES", "¿Hola ¡Mundo").len(), 2);
    assert!(check_single(&ml, "es-ES", "¡Hola! ¿Qué tal?").is_empty());
    assert_eq!(check_single(&ml, "de-DE", "Hallo , Welt .").len(), 2);
    assert!(check_single(&ml, "de-DE", "Hallo, Welt ...").is_empty());

    let ps = PunctuationSpacingRule;
    assert_eq!(check_single(&ps, "en-US", "Hello ; world,next").len(), 2);
    assert!(
        check_single(
            &ps,
            "en-US",
            "Value is .5 in .docx file, 1,000 items, https://a.b/c,d and... :)"
        )
        .is_empty()
    );
    assert!(check_single(&ps, "fr-FR", "Bonjour ; monde : oui ! non ?").is_empty());

    let rp = RepeatedPunctuationRule;
    assert_eq!(check_single(&rp, "en-US", "a,, b.. c?? d!! e;;").len(), 5);
    assert!(check_single(&rp, "en-US", "Wait... ../src").is_empty());

    let pv = PassiveVoiceRule;
    assert_eq!(
        check_single(
            &pv,
            "en-US",
            "It is built, was written, were sent, are made, been done."
        )
        .len(),
        5
    );
    assert!(
        check_single(
            &pv,
            "en-US",
            "Apples are red. They are United fans. We are in need."
        )
        .is_empty()
    );

    let wd = WordinessRule;
    let wd_spans = check_single(
        &wd,
        "en-US",
        "In order to win, due to the fact that at this point in time for the purpose of in the event that.",
    );
    assert_eq!(wd_spans.len(), 5);
    assert_eq!(wd_spans[0].suggestions, vec!["To".to_owned()]);

    let td = TypographyQuotesDashesRule;
    let td_spans = check_single(&td, "en-US", "word--word and word -- word...");
    assert_eq!(td_spans.len(), 3);
    assert!(check_single(&td, "en-US", "use --flag ----").is_empty());

    // Span cap respected even when input exceeds MAX_SPANS_PER_PARAGRAPH.
    let overflow_text = "a,, ".repeat(MAX_SPANS_PER_PARAGRAPH + 50);
    let capped = check_single(&rp, "en-US", &overflow_text);
    assert_eq!(capped.len(), MAX_SPANS_PER_PARAGRAPH);
}
