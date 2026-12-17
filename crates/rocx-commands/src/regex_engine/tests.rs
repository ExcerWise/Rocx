use rocx_contracts::FindMatchMode;

use super::{
    CompiledRegex, MAX_REGEX_AST_DEPTH, MAX_REGEX_GROUPS, MAX_REGEX_QUANTIFIER_BOUND,
    MAX_REGEX_STATES, MAX_REGEX_STEPS_PER_SCAN, MAX_REGEX_TOTAL_STEPS, RegexSpanMatch,
    expand_replacement_template,
};
use crate::limits::MAX_FIND_PATTERN_BYTES;

#[test]
fn regex_engine_matches_groups_alternation_classes_boundaries_and_expands_replacements() {
    // Unicode case-insensitive matching with captures and alternation
    let re = CompiledRegex::compile(
        r"\b(café|über)\s+([a-z0-9]+)\b",
        FindMatchMode::Regex,
        false,
    )
    .expect("valid regex compiles");
    assert_eq!(re.mode(), FindMatchMode::Regex);
    let haystack = "Visit CAFÉ 42 or ÜBER room9 today.";
    let mut steps = 0usize;
    let (hits, truncated) = re
        .find_iter_bounded(haystack, 16, &mut steps)
        .expect("scan succeeds");
    assert!(!truncated);
    assert_eq!(hits.len(), 2);
    assert_eq!(&haystack[hits[0].start..hits[0].end], "CAFÉ 42");
    assert_eq!(hits[0].group(1).map(|(s, e)| &haystack[s..e]), Some("CAFÉ"));
    assert_eq!(hits[0].group(2).map(|(s, e)| &haystack[s..e]), Some("42"));
    assert_eq!(&haystack[hits[1].start..hits[1].end], "ÜBER room9");
    assert_eq!(
        expand_replacement_template(
            r"$2-\1 ($&) $$ \\ $9 \9",
            FindMatchMode::Regex,
            haystack,
            &hits[0],
        ),
        r"42-CAFÉ (CAFÉ 42) $ \  "
    );
    assert_eq!(
        expand_replacement_template(r"$0 $1 \", FindMatchMode::Regex, haystack, &hits[0]),
        r"CAFÉ 42 CAFÉ \"
    );

    // Greedy vs lazy quantifiers
    let greedy = CompiledRegex::compile(r"<.*>", FindMatchMode::Regex, true).unwrap();
    let lazy = CompiledRegex::compile(r"<.*?>", FindMatchMode::Regex, true).unwrap();
    let html = "<a><b>";
    let (ghits, _) = greedy.find_iter_bounded(html, 8, &mut 0).unwrap();
    let (lhits, _) = lazy.find_iter_bounded(html, 8, &mut 0).unwrap();
    assert_eq!(ghits.len(), 1);
    assert_eq!(&html[ghits[0].start..ghits[0].end], "<a><b>");
    assert_eq!(lhits.len(), 2);
    assert_eq!(&html[lhits[0].start..lhits[0].end], "<a>");
    assert_eq!(&html[lhits[1].start..lhits[1].end], "<b>");

    let lazy_plus = CompiledRegex::compile(r"a+?", FindMatchMode::Regex, true).unwrap();
    let (lphits, _) = lazy_plus.find_iter_bounded("aaa", 8, &mut 0).unwrap();
    assert_eq!(lphits.len(), 3);

    let lazy_opt = CompiledRegex::compile(r"a??b", FindMatchMode::Regex, true).unwrap();
    let (lohits, _) = lazy_opt.find_iter_bounded("ab", 8, &mut 0).unwrap();
    assert_eq!(lohits[0].start, 0);
    assert_eq!(lohits[0].end, 2);

    let bounded_lazy = CompiledRegex::compile(r"a{1,3}?", FindMatchMode::Regex, true).unwrap();
    let (blhits, _) = bounded_lazy.find_iter_bounded("aaa", 8, &mut 0).unwrap();
    assert_eq!(blhits.len(), 3);

    // Anchors ^, $, \b, \B and non-capturing group
    let anchored = CompiledRegex::compile(r"^(?:foo|bar)\B", FindMatchMode::Regex, true).unwrap();
    let (ahits, _) = anchored.find_iter_bounded("foobar", 8, &mut 0).unwrap();
    assert_eq!(ahits.len(), 1);
    assert_eq!(&"foobar"[ahits[0].start..ahits[0].end], "foo");
    let (ahits_end, _) = CompiledRegex::compile(r"bar$", FindMatchMode::Regex, true)
        .unwrap()
        .find_iter_bounded("foobar", 8, &mut 0)
        .unwrap();
    assert_eq!(ahits_end.len(), 1);
    assert_eq!(ahits_end[0].start, 3);

    // Character classes & escapes: [^0-9], \d, \D, \w, \W, \s, \S, \t, \xNN, \u{NNNN}
    let classes = CompiledRegex::compile(
        r"[^0-9]\t\d+\s\w+\x21\u{00E9}\D\W\S",
        FindMatchMode::Regex,
        true,
    )
    .unwrap();
    let sample = "X\t99 ok!éa-Z";
    let (chits, _) = classes.find_iter_bounded(sample, 8, &mut 0).unwrap();
    assert_eq!(chits.len(), 1);
    assert_eq!(&sample[chits[0].start..chits[0].end], sample);
}

#[test]
fn wildcard_engine_matches_word_syntax_and_capture_groups() {
    // Word start/end + lazy *
    let th_words = CompiledRegex::compile(r"<th*>", FindMatchMode::Wildcard, false).unwrap();
    let text = "The other theme there";
    let (hits, _) = th_words.find_iter_bounded(text, 16, &mut 0).unwrap();
    let matched: Vec<&str> = hits.iter().map(|h| &text[h.start..h.end]).collect();
    assert_eq!(matched, vec!["The", "theme", "there"]);

    // Single char ?, negated [!0-9], @ (1+ previous), {n,m} bounds
    let wc = CompiledRegex::compile(r"[!0-9]?o@a{2,3}", FindMatchMode::Wildcard, true).unwrap();
    let (whits, _) = wc.find_iter_bounded("1xooaaax", 8, &mut 0).unwrap();
    assert_eq!(whits.len(), 1);
    assert_eq!(&"1xooaaax"[whits[0].start..whits[0].end], "xooaaa");

    // Capture groups and replacement expansion
    let names = CompiledRegex::compile(r"(Smith), (Jane)", FindMatchMode::Wildcard, true).unwrap();
    let name_text = "Smith, Jane";
    let (nhits, _) = names.find_iter_bounded(name_text, 4, &mut 0).unwrap();
    assert_eq!(nhits.len(), 1);
    assert_eq!(
        expand_replacement_template(r"\2 \1", FindMatchMode::Wildcard, name_text, &nhits[0]),
        "Jane Smith"
    );

    // Escaped wildcard literals and escaped char inside class
    let escaped =
        CompiledRegex::compile(r"\?\*\<\>\@[\!\-]", FindMatchMode::Wildcard, true).unwrap();
    let (ehits, _) = escaped.find_iter_bounded("a?*<>@!b", 4, &mut 0).unwrap();
    assert_eq!(ehits.len(), 1);
    assert_eq!(&"a?*<>@!b"[ehits[0].start..ehits[0].end], "?*<>@!");
}

#[test]
fn regex_engine_prevents_redos_and_bounds_steps_states_and_zero_length_loops() {
    // Adversarial nested quantifiers must terminate cleanly in linear time without ReDoS
    let redos_input = format!("{}!", "a".repeat(5000));
    for pat in [r"(a+)+b", r"((a*)*)*c", r"^([a-zA-Z]+)*$"] {
        let re = CompiledRegex::compile(pat, FindMatchMode::Regex, true)
            .expect("adversarial pattern compiles cleanly");
        let mut steps = 0usize;
        let (hits, _) = re
            .find_iter_bounded(&redos_input, 16, &mut steps)
            .expect("executes within step cap");
        assert!(hits.is_empty(), "expected no match for {pat}");
        assert!(steps <= MAX_REGEX_STEPS_PER_SCAN);
    }
    let end_star = CompiledRegex::compile(r"([a-zA-Z]+)*$", FindMatchMode::Regex, true)
        .expect("unanchored nested star compiles");
    let mut end_steps = 0usize;
    let (end_hits, _) = end_star
        .find_iter_bounded(&redos_input, 16, &mut end_steps)
        .expect("executes within step cap");
    assert_eq!(end_hits.len(), 1);
    assert_eq!(
        (end_hits[0].start, end_hits[0].end),
        (redos_input.len(), redos_input.len())
    );
    assert!(end_steps <= MAX_REGEX_STEPS_PER_SCAN);

    // Quantifier bound cap
    assert!(
        CompiledRegex::compile(
            &format!("a{{{}}}", MAX_REGEX_QUANTIFIER_BOUND + 1),
            FindMatchMode::Regex,
            true
        )
        .is_err()
    );
    assert!(CompiledRegex::compile("a{99999}", FindMatchMode::Regex, true).is_err());

    // AST depth cap
    let deep = format!(
        "{}a{}",
        "(?:".repeat(MAX_REGEX_AST_DEPTH + 1),
        ")".repeat(MAX_REGEX_AST_DEPTH + 1)
    );
    assert!(CompiledRegex::compile(&deep, FindMatchMode::Regex, true).is_err());

    // Group count cap (> 9)
    let too_many_groups = "(a)".repeat(MAX_REGEX_GROUPS + 1);
    assert!(CompiledRegex::compile(&too_many_groups, FindMatchMode::Regex, true).is_err());

    // NFA state cap (> 256)
    let too_many_states = "a".repeat(MAX_REGEX_STATES + 1);
    assert!(CompiledRegex::compile(&too_many_states, FindMatchMode::Regex, true).is_err());

    // Per-scan and total steps cap enforcement
    let complex = CompiledRegex::compile(r"(a|b|c|d){20}z", FindMatchMode::Regex, true).unwrap();
    let huge_miss = "a".repeat(10_000);
    assert!(complex.find_iter_bounded(&huge_miss, 4, &mut 0).is_err());

    let simple = CompiledRegex::compile("a", FindMatchMode::Regex, true).unwrap();
    let mut exhausted = MAX_REGEX_TOTAL_STEPS;
    assert!(simple.find_iter_bounded("aaaa", 4, &mut exhausted).is_err());

    // Zero-length matches advance cleanly across ASCII and multi-byte scalars without loops
    for zpat in ["^", "$", "a*"] {
        let re = CompiledRegex::compile(zpat, FindMatchMode::Regex, true).unwrap();
        let (hits, _) = re.find_iter_bounded("éß", 32, &mut 0).unwrap();
        assert!(!hits.is_empty());
    }

    // Out-of-bounds or unmatched group in replacement safely expands to ""
    let dummy = RegexSpanMatch {
        start: 0,
        end: 2,
        captures: vec![None],
    };
    assert_eq!(
        expand_replacement_template("$1$9\\9", FindMatchMode::Regex, "ab", &dummy),
        ""
    );
}

#[test]
fn regex_engine_handles_literal_truncation_and_unicode_edge_cases() {
    // Literal mode (case-sensitive and Unicode case-insensitive) + no template expansion
    let lit_cs = CompiledRegex::compile("Foo", FindMatchMode::Literal, true).unwrap();
    let (cs_hits, trunc_cs) = lit_cs.find_iter_bounded("Foo foo Foo", 1, &mut 0).unwrap();
    assert!(trunc_cs);
    assert_eq!(cs_hits.len(), 1);
    assert_eq!(
        expand_replacement_template("$1\\2$$", FindMatchMode::Literal, "Foo", &cs_hits[0]),
        "$1\\2$$"
    );

    let lit_ci = CompiledRegex::compile("σ", FindMatchMode::Literal, false).unwrap();
    let (ci_hits, trunc_ci) = lit_ci.find_iter_bounded("Σ ς", 8, &mut 0).unwrap();
    assert!(!trunc_ci);
    assert_eq!(ci_hits.len(), 2);

    // Greek Sigma / Final Sigma case-insensitive character class and range
    let greek = CompiledRegex::compile(r"[α-ω]+", FindMatchMode::Regex, false).unwrap();
    let (ghits, _) = greek.find_iter_bounded("ΣςΑ", 4, &mut 0).unwrap();
    assert_eq!(ghits.len(), 1);
    assert_eq!(ghits[0].end, "ΣςΑ".len());

    // Nested Kleene star with empty capture yields Some((0, 0))
    let nested_star = CompiledRegex::compile(r"(a*)*", FindMatchMode::Regex, true).unwrap();
    let (nhits, _) = nested_star.find_iter_bounded("", 4, &mut 0).unwrap();
    assert_eq!(nhits.len(), 1);
    assert_eq!(nhits[0].group(1), Some((0, 0)));

    // Truncation check at exact max_matches vs overflow
    let re = CompiledRegex::compile("a", FindMatchMode::Regex, true).unwrap();
    let (exact, trunc_exact) = re.find_iter_bounded("aa", 2, &mut 0).unwrap();
    assert!(!trunc_exact);
    assert_eq!(exact.len(), 2);
    let (capped, trunc_cap) = re.find_iter_bounded("aaa", 2, &mut 0).unwrap();
    assert!(trunc_cap);
    assert_eq!(capped.len(), 2);

    // Alternation priority, exact/open bounds, empty haystack, max_matches = 0, and escape combos
    let alt1 = CompiledRegex::compile("a|ab", FindMatchMode::Regex, true).unwrap();
    let alt2 = CompiledRegex::compile("ab|a", FindMatchMode::Regex, true).unwrap();
    let (h1, _) = alt1.find_iter_bounded("ab", 4, &mut 0).unwrap();
    let (h2, _) = alt2.find_iter_bounded("ab", 4, &mut 0).unwrap();
    assert_eq!((h1[0].start, h1[0].end), (0, 1));
    assert_eq!((h2[0].start, h2[0].end), (0, 2));

    let open_bound = CompiledRegex::compile("a{2,}", FindMatchMode::Regex, true).unwrap();
    assert!(
        open_bound
            .find_iter_bounded("a", 4, &mut 0)
            .unwrap()
            .0
            .is_empty()
    );
    let (ob_hits, _) = open_bound.find_iter_bounded("aaaa", 4, &mut 0).unwrap();
    assert_eq!((ob_hits[0].start, ob_hits[0].end), (0, 4));

    let zero_bound = CompiledRegex::compile("a{0}b", FindMatchMode::Regex, true).unwrap();
    let (zb_hits, _) = zero_bound.find_iter_bounded("ab", 4, &mut 0).unwrap();
    assert_eq!((zb_hits[0].start, zb_hits[0].end), (1, 2));

    let empty_re = CompiledRegex::compile("a*", FindMatchMode::Regex, true).unwrap();
    let (eh, etrunc) = empty_re.find_iter_bounded("", 4, &mut 0).unwrap();
    assert!(!etrunc);
    assert_eq!(eh.len(), 1);
    assert_eq!((eh[0].start, eh[0].end), (0, 0));

    let (zero_cap, zero_trunc) = re.find_iter_bounded("aa", 0, &mut 0).unwrap();
    assert!(zero_trunc);
    assert!(zero_cap.is_empty());

    let cap_re = CompiledRegex::compile("(x)", FindMatchMode::Regex, true).unwrap();
    let (ch, _) = cap_re.find_iter_bounded("x", 4, &mut 0).unwrap();
    assert_eq!(
        expand_replacement_template(r"$$$1\\1$x\x$", FindMatchMode::Regex, "x", &ch[0]),
        r"$x\1$x\x$"
    );
}

#[test]
fn regex_engine_rejects_malformed_regex_and_wildcard_patterns() {
    for bad in [
        "",
        "(abc",
        "abc)",
        "(?i)a",
        "[abc",
        "[]",
        "[^]",
        "[z-a]",
        r"[\d-a]",
        r"[a-\s]",
        "a{5,2}",
        "a{",
        "a{}",
        "a{1,2",
        "*a",
        "^*",
        r"\b+",
        "a**",
        r"a\",
        r"\q",
        r"\x1",
        r"\u1234",
        r"\u{}",
        r"\u{1234567}",
        r"\u{110000}",
    ] {
        assert!(
            CompiledRegex::compile(bad, FindMatchMode::Regex, true).is_err(),
            "expected regex error for `{bad}`"
        );
    }
    assert!(
        CompiledRegex::compile(
            &"a".repeat(MAX_FIND_PATTERN_BYTES + 1),
            FindMatchMode::Regex,
            true
        )
        .is_err()
    );
    for bad_wc in ["[!", "[!]", "(a", "a)", "@", "*@", "<@", "a\\", "[a\\"] {
        assert!(
            CompiledRegex::compile(bad_wc, FindMatchMode::Wildcard, true).is_err(),
            "expected wildcard error for `{bad_wc}`"
        );
    }
}
