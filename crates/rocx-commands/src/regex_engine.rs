#![forbid(unsafe_code)]

//! Bounded linear-time Thompson NFA / PikeVM regex and Word wildcard engine.

use rocx_contracts::FindMatchMode;

use crate::error::CommandError;
use crate::limits::MAX_FIND_PATTERN_BYTES;

/// Maximum AST nesting depth accepted during regex or wildcard compilation.
pub const MAX_REGEX_AST_DEPTH: usize = 32;
/// Maximum Thompson NFA state count permitted for a compiled pattern.
pub const MAX_REGEX_STATES: usize = 256;
/// Maximum capture groups supported (`$1`..`$9`, `\1`..`\9`).
pub const MAX_REGEX_GROUPS: usize = 9;
/// Maximum explicit repetition count permitted in quantifiers.
pub const MAX_REGEX_QUANTIFIER_BOUND: usize = 64;
/// Maximum NFA simulation steps permitted per `find_iter_bounded` scan.
pub const MAX_REGEX_STEPS_PER_SCAN: usize = 250_000;
/// Maximum cumulative NFA simulation steps permitted across a search operation.
pub const MAX_REGEX_TOTAL_STEPS: usize = 2_000_000;

const UNPATCHED: usize = usize::MAX;

/// Non-overlapping byte match span and captured sub-group byte ranges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegexSpanMatch {
    /// Inclusive UTF-8 byte start offset in the searched haystack.
    pub start: usize,
    /// Exclusive UTF-8 byte end offset in the searched haystack.
    pub end: usize,
    /// Captured group byte ranges for groups `1..=group_count` (`captures[0]` is `$1`).
    pub captures: Vec<Option<(usize, usize)>>,
}

impl RegexSpanMatch {
    /// Returns the byte range for capture group `index` (`0` = full match, `1..=9` = subgroup).
    #[must_use]
    pub fn group(&self, index: usize) -> Option<(usize, usize)> {
        if index == 0 {
            Some((self.start, self.end))
        } else {
            self.captures.get(index - 1).copied().flatten()
        }
    }
}

/// Compiled bounded regex, Word wildcard, or literal pattern matcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledRegex {
    mode: FindMatchMode,
    match_case: bool,
    program: CompiledProgram,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CompiledProgram {
    Literal { raw: String, chars: Vec<char> },
    Nfa(NfaProgram),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NfaProgram {
    states: Vec<NfaState>,
    start_state: usize,
    group_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum NfaState {
    Match,
    StartMatch { out: usize },
    SkipAny { out: usize },
    Char { pred: CharPred, out: usize },
    Assert { kind: AssertKind, out: usize },
    Split { primary: usize, secondary: usize },
    Jump { out: usize },
    SaveStart { group: usize, out: usize },
    SaveEnd { group: usize, out: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CharPred {
    Literal(char),
    Any { include_newline: bool },
    Class(CharClass),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AssertKind {
    StartOfText,
    EndOfText,
    WordBoundary,
    NonWordBoundary,
    WordStart,
    WordEnd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CharClass {
    negated: bool,
    items: Vec<ClassItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClassItem {
    Single(char),
    Range(char, char),
    Digit,
    NonDigit,
    Word,
    NonWord,
    Space,
    NonSpace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Ast {
    Empty,
    Char(char),
    AnyChar {
        include_newline: bool,
    },
    Class(CharClass),
    Assert(AssertKind),
    Concat(Vec<Ast>),
    Alt(Vec<Ast>),
    Repeat {
        inner: Box<Ast>,
        min: usize,
        max: Option<usize>,
        greedy: bool,
    },
    Group {
        group_idx: Option<usize>,
        inner: Box<Ast>,
    },
}

impl CompiledRegex {
    /// Compiles a bounded regex, Word wildcard, or literal pattern.
    pub fn compile(
        pattern: &str,
        mode: FindMatchMode,
        match_case: bool,
    ) -> Result<Self, CommandError> {
        validate_pattern_bounds(pattern)?;
        let program = match mode {
            FindMatchMode::Literal => CompiledProgram::Literal {
                raw: pattern.to_owned(),
                chars: pattern.chars().collect(),
            },
            FindMatchMode::Regex | FindMatchMode::Wildcard => {
                let mut parser = Parser::new(pattern, mode);
                let ast = parser.parse()?;
                let nfa = NfaBuilder::compile(&ast, parser.group_count)?;
                CompiledProgram::Nfa(nfa)
            }
        };
        Ok(Self {
            mode,
            match_case,
            program,
        })
    }

    /// Returns the matching mode configured for this compiled pattern.
    #[must_use]
    pub const fn mode(&self) -> FindMatchMode {
        self.mode
    }

    /// Finds non-overlapping matches in `haystack`, bounded by `max_matches` and step budgets.
    pub fn find_iter_bounded(
        &self,
        haystack: &str,
        max_matches: usize,
        total_steps: &mut usize,
    ) -> Result<(Vec<RegexSpanMatch>, bool), CommandError> {
        if *total_steps > MAX_REGEX_TOTAL_STEPS {
            return Err(total_step_budget_error());
        }
        match &self.program {
            CompiledProgram::Literal { raw, chars } => find_literal_bounded(
                raw,
                chars,
                self.match_case,
                haystack,
                max_matches,
                total_steps,
            ),
            CompiledProgram::Nfa(nfa) => {
                find_nfa_bounded(nfa, self.match_case, haystack, max_matches, total_steps)
            }
        }
    }
}

/// Expands `$0`/`$&`, `$1`–`$9`, `\1`–`\9`, and `$$`/`\\` escapes in `template`.
#[must_use]
pub fn expand_replacement_template(
    template: &str,
    mode: FindMatchMode,
    haystack: &str,
    hit: &RegexSpanMatch,
) -> String {
    if mode == FindMatchMode::Literal {
        return template.to_owned();
    }
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '$' => expand_dollar_escape(&mut chars, haystack, hit, &mut out),
            '\\' => expand_backslash_escape(&mut chars, haystack, hit, &mut out),
            other => out.push(other),
        }
    }
    out
}

fn expand_dollar_escape(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    haystack: &str,
    hit: &RegexSpanMatch,
    out: &mut String,
) {
    match chars.peek().copied() {
        Some('$') => {
            chars.next();
            out.push('$');
        }
        Some('&' | '0') => {
            chars.next();
            push_span_slice(haystack, hit.group(0), out);
        }
        Some(d @ '1'..='9') => {
            chars.next();
            let idx = (d as usize) - ('0' as usize);
            push_span_slice(haystack, hit.group(idx), out);
        }
        _ => out.push('$'),
    }
}

fn expand_backslash_escape(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    haystack: &str,
    hit: &RegexSpanMatch,
    out: &mut String,
) {
    match chars.peek().copied() {
        Some('\\') => {
            chars.next();
            out.push('\\');
        }
        Some(d @ '1'..='9') => {
            chars.next();
            let idx = (d as usize) - ('0' as usize);
            push_span_slice(haystack, hit.group(idx), out);
        }
        _ => out.push('\\'),
    }
}

fn push_span_slice(haystack: &str, span: Option<(usize, usize)>, out: &mut String) {
    if let Some((start, end)) = span
        && let Some(slice) = haystack.get(start..end)
    {
        out.push_str(slice);
    }
}

fn validate_pattern_bounds(pattern: &str) -> Result<(), CommandError> {
    if pattern.is_empty() {
        return Err(CommandError::BadRequest(
            "search pattern cannot be empty".to_owned(),
        ));
    }
    if pattern.len() > MAX_FIND_PATTERN_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "search pattern length {} exceeds {MAX_FIND_PATTERN_BYTES} bytes",
            pattern.len()
        )));
    }
    Ok(())
}

fn total_step_budget_error() -> CommandError {
    CommandError::BadRequest(format!(
        "regex search exceeded total step budget ({MAX_REGEX_TOTAL_STEPS})"
    ))
}

fn scan_step_budget_error() -> CommandError {
    CommandError::BadRequest(format!(
        "regex scan exceeded per-scan step budget ({MAX_REGEX_STEPS_PER_SCAN})"
    ))
}

fn bump_step(scan_steps: &mut usize, total_steps: &mut usize) -> Result<(), CommandError> {
    *scan_steps = scan_steps.saturating_add(1);
    *total_steps = total_steps.saturating_add(1);
    if *scan_steps > MAX_REGEX_STEPS_PER_SCAN {
        return Err(scan_step_budget_error());
    }
    if *total_steps > MAX_REGEX_TOTAL_STEPS {
        return Err(total_step_budget_error());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Unicode scalar folding, predicates, and boundary helpers
// ---------------------------------------------------------------------------

fn single_lower(c: char) -> Option<char> {
    let mut it = c.to_lowercase();
    let first = it.next()?;
    it.next().is_none().then_some(first)
}

fn single_upper(c: char) -> Option<char> {
    let mut it = c.to_uppercase();
    let first = it.next()?;
    it.next().is_none().then_some(first)
}

fn chars_match(expected: char, actual: char, match_case: bool) -> bool {
    if expected == actual {
        return true;
    }
    if match_case {
        return false;
    }
    if let (Some(a), Some(b)) = (single_lower(expected), single_lower(actual))
        && a == b
    {
        return true;
    }
    if let (Some(a), Some(b)) = (single_upper(expected), single_upper(actual))
        && a == b
    {
        return true;
    }
    false
}

fn range_matches(lo: char, hi: char, ch: char, match_case: bool) -> bool {
    if ch >= lo && ch <= hi {
        return true;
    }
    if match_case {
        return false;
    }
    if let Some(lc) = single_lower(ch)
        && lc >= lo
        && lc <= hi
    {
        return true;
    }
    if let Some(uc) = single_upper(ch)
        && uc >= lo
        && uc <= hi
    {
        return true;
    }
    false
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn prev_char_at(haystack: &str, pos: usize) -> Option<char> {
    haystack.get(..pos)?.chars().next_back()
}

fn next_char_at(haystack: &str, pos: usize) -> Option<char> {
    haystack.get(pos..)?.chars().next()
}

fn next_scalar_pos(haystack: &str, pos: usize) -> usize {
    next_char_at(haystack, pos).map_or(haystack.len(), |c| pos + c.len_utf8())
}

fn eval_assertion(kind: AssertKind, haystack: &str, pos: usize) -> bool {
    match kind {
        AssertKind::StartOfText => pos == 0,
        AssertKind::EndOfText => pos == haystack.len(),
        AssertKind::WordBoundary => {
            let prev_w = prev_char_at(haystack, pos).is_some_and(is_word_char);
            let next_w = next_char_at(haystack, pos).is_some_and(is_word_char);
            prev_w != next_w
        }
        AssertKind::NonWordBoundary => {
            let prev_w = prev_char_at(haystack, pos).is_some_and(is_word_char);
            let next_w = next_char_at(haystack, pos).is_some_and(is_word_char);
            prev_w == next_w
        }
        AssertKind::WordStart => {
            let prev_w = prev_char_at(haystack, pos).is_some_and(is_word_char);
            let next_w = next_char_at(haystack, pos).is_some_and(is_word_char);
            !prev_w && next_w
        }
        AssertKind::WordEnd => {
            let prev_w = prev_char_at(haystack, pos).is_some_and(is_word_char);
            let next_w = next_char_at(haystack, pos).is_some_and(is_word_char);
            prev_w && !next_w
        }
    }
}

impl ClassItem {
    fn matches(self, ch: char, match_case: bool) -> bool {
        match self {
            Self::Single(c) => chars_match(c, ch, match_case),
            Self::Range(lo, hi) => range_matches(lo, hi, ch, match_case),
            Self::Digit => ch.is_ascii_digit(),
            Self::NonDigit => !ch.is_ascii_digit(),
            Self::Word => is_word_char(ch),
            Self::NonWord => !is_word_char(ch),
            Self::Space => ch.is_whitespace(),
            Self::NonSpace => !ch.is_whitespace(),
        }
    }
}

impl CharClass {
    fn matches(&self, ch: char, match_case: bool) -> bool {
        let matched = self.items.iter().any(|item| item.matches(ch, match_case));
        if self.negated { !matched } else { matched }
    }
}

impl CharPred {
    fn matches(&self, ch: char, match_case: bool) -> bool {
        match self {
            Self::Literal(target) => chars_match(*target, ch, match_case),
            Self::Any { include_newline } => *include_newline || ch != '\n',
            Self::Class(cls) => cls.matches(ch, match_case),
        }
    }
}

// ---------------------------------------------------------------------------
// Parser (Regex & Word Wildcards -> shared AST)
// ---------------------------------------------------------------------------

enum EscapeResult {
    Char(char),
    Class(ClassItem),
    Assert(AssertKind),
}

enum ClassToken {
    Single(char),
    Shorthand(ClassItem),
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    mode: FindMatchMode,
    group_count: usize,
}

impl<'a> Parser<'a> {
    const fn new(src: &'a str, mode: FindMatchMode) -> Self {
        Self {
            src,
            pos: 0,
            mode,
            group_count: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.src.get(self.pos..)?.chars().next()
    }

    fn advance(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn eat(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.pos += expected.len_utf8();
            true
        } else {
            false
        }
    }

    fn alloc_group(&mut self) -> Result<usize, CommandError> {
        if self.group_count >= MAX_REGEX_GROUPS {
            return Err(CommandError::BadRequest(format!(
                "capture group count exceeds maximum ({MAX_REGEX_GROUPS})"
            )));
        }
        let idx = self.group_count;
        self.group_count += 1;
        Ok(idx)
    }

    fn check_depth(depth: usize) -> Result<(), CommandError> {
        if depth > MAX_REGEX_AST_DEPTH {
            return Err(CommandError::BadRequest(format!(
                "pattern nesting depth exceeds maximum ({MAX_REGEX_AST_DEPTH})"
            )));
        }
        Ok(())
    }

    fn parse(&mut self) -> Result<Ast, CommandError> {
        let ast = match self.mode {
            FindMatchMode::Regex => self.parse_regex_alt(0)?,
            FindMatchMode::Wildcard => self.parse_wildcard_seq(0)?,
            FindMatchMode::Literal => Ast::Empty,
        };
        if let Some(trailing) = self.peek() {
            return Err(CommandError::BadRequest(format!(
                "unexpected trailing `{trailing}` in search pattern"
            )));
        }
        Ok(ast)
    }

    fn parse_regex_alt(&mut self, depth: usize) -> Result<Ast, CommandError> {
        Self::check_depth(depth)?;
        let mut branches = vec![self.parse_regex_concat(depth)?];
        while self.eat('|') {
            branches.push(self.parse_regex_concat(depth)?);
        }
        if branches.len() == 1 {
            Ok(branches.remove(0))
        } else {
            Ok(Ast::Alt(branches))
        }
    }

    fn parse_regex_concat(&mut self, depth: usize) -> Result<Ast, CommandError> {
        let mut seq = Vec::new();
        while let Some(ch) = self.peek() {
            if matches!(ch, '|' | ')') {
                break;
            }
            seq.push(self.parse_regex_quantified(depth)?);
        }
        Ok(compact_concat(seq))
    }

    fn parse_regex_quantified(&mut self, depth: usize) -> Result<Ast, CommandError> {
        let atom = self.parse_regex_atom(depth)?;
        let Some((min, max, greedy)) = self.parse_regex_quantifier()? else {
            return Ok(atom);
        };
        if matches!(atom, Ast::Assert(_)) {
            return Err(CommandError::BadRequest(
                "cannot apply quantifier to zero-width assertion".to_owned(),
            ));
        }
        Ok(Ast::Repeat {
            inner: Box::new(atom),
            min,
            max,
            greedy,
        })
    }

    fn parse_regex_atom(&mut self, depth: usize) -> Result<Ast, CommandError> {
        let Some(ch) = self.peek() else {
            return Err(CommandError::BadRequest(
                "unexpected end of regex pattern".to_owned(),
            ));
        };
        match ch {
            '*' | '+' | '?' | '{' | '}' => Err(CommandError::BadRequest(format!(
                "unexpected quantifier `{ch}` without preceding atom"
            ))),
            '(' => self.parse_regex_group(depth + 1),
            '[' => self.parse_char_class(false).map(Ast::Class),
            '.' => {
                self.advance();
                Ok(Ast::AnyChar {
                    include_newline: false,
                })
            }
            '^' => {
                self.advance();
                Ok(Ast::Assert(AssertKind::StartOfText))
            }
            '$' => {
                self.advance();
                Ok(Ast::Assert(AssertKind::EndOfText))
            }
            '\\' => self.parse_regex_escape_ast(),
            other => {
                self.advance();
                Ok(Ast::Char(other))
            }
        }
    }

    fn parse_regex_group(&mut self, depth: usize) -> Result<Ast, CommandError> {
        Self::check_depth(depth)?;
        self.advance(); // '('
        let group_idx = if self
            .src
            .get(self.pos..)
            .is_some_and(|s| s.starts_with("?:"))
        {
            self.pos += 2;
            None
        } else if self.peek() == Some('?') {
            return Err(CommandError::BadRequest(
                "unsupported group syntax; only `(...)` and `(?:...)` are supported".to_owned(),
            ));
        } else {
            Some(self.alloc_group()?)
        };
        let inner = self.parse_regex_alt(depth)?;
        if !self.eat(')') {
            return Err(CommandError::BadRequest(
                "unclosed `(` in regex pattern".to_owned(),
            ));
        }
        Ok(Ast::Group {
            group_idx,
            inner: Box::new(inner),
        })
    }

    fn parse_regex_quantifier(
        &mut self,
    ) -> Result<Option<(usize, Option<usize>, bool)>, CommandError> {
        let (min, max) = match self.peek() {
            Some('*') => {
                self.advance();
                (0, None)
            }
            Some('+') => {
                self.advance();
                (1, None)
            }
            Some('?') => {
                self.advance();
                (0, Some(1))
            }
            Some('{') => self.parse_brace_quantifier()?,
            _ => return Ok(None),
        };
        let greedy = !self.eat('?');
        Ok(Some((min, max, greedy)))
    }

    fn parse_brace_quantifier(&mut self) -> Result<(usize, Option<usize>), CommandError> {
        self.advance(); // '{'
        let min = self.parse_quantifier_number()?;
        if self.eat('}') {
            return Ok((min, Some(min)));
        }
        if !self.eat(',') {
            return Err(CommandError::BadRequest(
                "malformed `{...}` quantifier".to_owned(),
            ));
        }
        if self.eat('}') {
            return Ok((min, None));
        }
        let max = self.parse_quantifier_number()?;
        if !self.eat('}') {
            return Err(CommandError::BadRequest(
                "unclosed `{...}` quantifier".to_owned(),
            ));
        }
        if max < min {
            return Err(CommandError::BadRequest(format!(
                "quantifier maximum {max} is less than minimum {min}"
            )));
        }
        Ok((min, Some(max)))
    }

    fn parse_quantifier_number(&mut self) -> Result<usize, CommandError> {
        let mut value: usize = 0;
        let mut digits = 0usize;
        while let Some(d @ '0'..='9') = self.peek() {
            self.advance();
            digits += 1;
            let digit = (d as usize) - ('0' as usize);
            value = value.saturating_mul(10).saturating_add(digit);
            if value > MAX_REGEX_QUANTIFIER_BOUND {
                return Err(CommandError::BadRequest(format!(
                    "quantifier bound exceeds maximum ({MAX_REGEX_QUANTIFIER_BOUND})"
                )));
            }
        }
        if digits == 0 {
            return Err(CommandError::BadRequest(
                "expected digit inside `{...}` quantifier".to_owned(),
            ));
        }
        Ok(value)
    }

    fn parse_regex_escape_ast(&mut self) -> Result<Ast, CommandError> {
        match self.parse_regex_escape(false)? {
            EscapeResult::Char(c) => Ok(Ast::Char(c)),
            EscapeResult::Assert(kind) => Ok(Ast::Assert(kind)),
            EscapeResult::Class(item) => Ok(Ast::Class(CharClass {
                negated: false,
                items: vec![item],
            })),
        }
    }

    fn parse_regex_escape(&mut self, in_class: bool) -> Result<EscapeResult, CommandError> {
        self.advance(); // '\\'
        let Some(esc) = self.advance() else {
            return Err(CommandError::BadRequest(
                "trailing `\\` escape in pattern".to_owned(),
            ));
        };
        match esc {
            'd' => Ok(EscapeResult::Class(ClassItem::Digit)),
            'D' => Ok(EscapeResult::Class(ClassItem::NonDigit)),
            'w' => Ok(EscapeResult::Class(ClassItem::Word)),
            'W' => Ok(EscapeResult::Class(ClassItem::NonWord)),
            's' => Ok(EscapeResult::Class(ClassItem::Space)),
            'S' => Ok(EscapeResult::Class(ClassItem::NonSpace)),
            'b' if !in_class => Ok(EscapeResult::Assert(AssertKind::WordBoundary)),
            'B' if !in_class => Ok(EscapeResult::Assert(AssertKind::NonWordBoundary)),
            't' => Ok(EscapeResult::Char('\t')),
            'n' => Ok(EscapeResult::Char('\n')),
            'r' => Ok(EscapeResult::Char('\r')),
            'x' => self.parse_hex_escape().map(EscapeResult::Char),
            'u' => self.parse_unicode_brace_escape().map(EscapeResult::Char),
            c if c.is_ascii_punctuation() => Ok(EscapeResult::Char(c)),
            other => Err(CommandError::BadRequest(format!(
                "unsupported escape sequence `\\{other}`"
            ))),
        }
    }

    fn parse_hex_escape(&mut self) -> Result<char, CommandError> {
        let mut val: u32 = 0;
        for _ in 0..2 {
            let Some(digit) = self.advance().and_then(|c| c.to_digit(16)) else {
                return Err(CommandError::BadRequest(
                    "invalid `\\xNN` hex escape".to_owned(),
                ));
            };
            val = (val << 4) | digit;
        }
        char::from_u32(val)
            .ok_or_else(|| CommandError::BadRequest("invalid `\\xNN` scalar".to_owned()))
    }

    fn parse_unicode_brace_escape(&mut self) -> Result<char, CommandError> {
        if !self.eat('{') {
            return Err(CommandError::BadRequest(
                "expected `{` after `\\u` escape".to_owned(),
            ));
        }
        let mut val: u32 = 0;
        let mut count = 0usize;
        while let Some(c) = self.peek() {
            if c == '}' {
                break;
            }
            let Some(digit) = self.advance().and_then(|d| d.to_digit(16)) else {
                return Err(CommandError::BadRequest(
                    "invalid hex digit in `\\u{...}` escape".to_owned(),
                ));
            };
            count += 1;
            if count > 6 {
                return Err(CommandError::BadRequest(
                    "too many hex digits in `\\u{...}` escape".to_owned(),
                ));
            }
            val = (val << 4) | digit;
        }
        if count == 0 || !self.eat('}') {
            return Err(CommandError::BadRequest(
                "malformed `\\u{...}` escape".to_owned(),
            ));
        }
        char::from_u32(val).ok_or_else(|| {
            CommandError::BadRequest("invalid Unicode scalar in `\\u{...}` escape".to_owned())
        })
    }

    fn parse_char_class(&mut self, wildcard_mode: bool) -> Result<CharClass, CommandError> {
        self.advance(); // '['
        let neg_char = if wildcard_mode { '!' } else { '^' };
        let negated = self.eat(neg_char);
        let mut items = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == ']' {
                self.advance();
                if items.is_empty() {
                    return Err(CommandError::BadRequest(
                        "empty character class `[]`".to_owned(),
                    ));
                }
                return Ok(CharClass { negated, items });
            }
            self.parse_next_class_item(wildcard_mode, &mut items)?;
        }
        Err(CommandError::BadRequest(
            "unclosed `[` character class".to_owned(),
        ))
    }

    fn parse_next_class_item(
        &mut self,
        wildcard_mode: bool,
        items: &mut Vec<ClassItem>,
    ) -> Result<(), CommandError> {
        if self.peek() == Some('-') && !items.is_empty() && !self.next_is_closing_bracket() {
            return self.parse_class_range(wildcard_mode, items);
        }
        match self.parse_class_token(wildcard_mode)? {
            ClassToken::Single(c) => items.push(ClassItem::Single(c)),
            ClassToken::Shorthand(item) => items.push(item),
        }
        Ok(())
    }

    fn next_is_closing_bracket(&self) -> bool {
        self.src.get(self.pos + 1..).and_then(|s| s.chars().next()) == Some(']')
    }

    fn parse_class_range(
        &mut self,
        wildcard_mode: bool,
        items: &mut Vec<ClassItem>,
    ) -> Result<(), CommandError> {
        let Some(ClassItem::Single(lo)) = items.last().copied() else {
            return Err(CommandError::BadRequest(
                "invalid character class range start".to_owned(),
            ));
        };
        self.advance(); // '-'
        let ClassToken::Single(hi) = self.parse_class_token(wildcard_mode)? else {
            return Err(CommandError::BadRequest(
                "invalid character class range end".to_owned(),
            ));
        };
        if lo > hi {
            return Err(CommandError::BadRequest(format!(
                "character range `{lo}-{hi}` is out of order"
            )));
        }
        items.pop();
        items.push(ClassItem::Range(lo, hi));
        Ok(())
    }

    fn parse_class_token(&mut self, wildcard_mode: bool) -> Result<ClassToken, CommandError> {
        let Some(ch) = self.peek() else {
            return Err(CommandError::BadRequest(
                "unclosed `[` character class".to_owned(),
            ));
        };
        if ch == '\\' {
            if wildcard_mode {
                self.advance();
                let lit = self.advance().ok_or_else(|| {
                    CommandError::BadRequest("trailing `\\` inside character class".to_owned())
                })?;
                return Ok(ClassToken::Single(lit));
            }
            return match self.parse_regex_escape(true)? {
                EscapeResult::Char(c) => Ok(ClassToken::Single(c)),
                EscapeResult::Class(item) => Ok(ClassToken::Shorthand(item)),
                EscapeResult::Assert(_) => Err(CommandError::BadRequest(
                    "invalid assertion inside character class".to_owned(),
                )),
            };
        }
        self.advance();
        Ok(ClassToken::Single(ch))
    }

    // --- Word / LibreOffice Wildcard Parser ---

    fn parse_wildcard_seq(&mut self, depth: usize) -> Result<Ast, CommandError> {
        Self::check_depth(depth)?;
        let mut seq = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == ')' {
                break;
            }
            seq.push(self.parse_wildcard_quantified(depth)?);
        }
        Ok(compact_concat(seq))
    }

    fn parse_wildcard_quantified(&mut self, depth: usize) -> Result<Ast, CommandError> {
        let atom = self.parse_wildcard_atom(depth)?;
        let Some((min, max)) = self.parse_wildcard_quantifier()? else {
            return Ok(atom);
        };
        if matches!(atom, Ast::Assert(_) | Ast::Repeat { .. }) {
            return Err(CommandError::BadRequest(
                "invalid wildcard quantifier target".to_owned(),
            ));
        }
        Ok(Ast::Repeat {
            inner: Box::new(atom),
            min,
            max,
            greedy: true,
        })
    }

    fn parse_wildcard_atom(&mut self, depth: usize) -> Result<Ast, CommandError> {
        let Some(ch) = self.peek() else {
            return Err(CommandError::BadRequest(
                "unexpected end of wildcard pattern".to_owned(),
            ));
        };
        match ch {
            '@' | '{' | '}' => Err(CommandError::BadRequest(format!(
                "unexpected wildcard quantifier `{ch}` without preceding atom"
            ))),
            '(' => self.parse_wildcard_group(depth + 1),
            '[' => self.parse_char_class(true).map(Ast::Class),
            '?' => {
                self.advance();
                Ok(Ast::AnyChar {
                    include_newline: true,
                })
            }
            '*' => {
                self.advance();
                Ok(Ast::Repeat {
                    inner: Box::new(Ast::AnyChar {
                        include_newline: true,
                    }),
                    min: 0,
                    max: None,
                    greedy: false,
                })
            }
            '<' => {
                self.advance();
                Ok(Ast::Assert(AssertKind::WordStart))
            }
            '>' => {
                self.advance();
                Ok(Ast::Assert(AssertKind::WordEnd))
            }
            '\\' => {
                self.advance();
                let lit = self.advance().ok_or_else(|| {
                    CommandError::BadRequest("trailing `\\` escape in wildcard pattern".to_owned())
                })?;
                Ok(Ast::Char(lit))
            }
            other => {
                self.advance();
                Ok(Ast::Char(other))
            }
        }
    }

    fn parse_wildcard_group(&mut self, depth: usize) -> Result<Ast, CommandError> {
        Self::check_depth(depth)?;
        self.advance(); // '('
        let group_idx = Some(self.alloc_group()?);
        let inner = self.parse_wildcard_seq(depth)?;
        if !self.eat(')') {
            return Err(CommandError::BadRequest(
                "unclosed `(` in wildcard pattern".to_owned(),
            ));
        }
        Ok(Ast::Group {
            group_idx,
            inner: Box::new(inner),
        })
    }

    fn parse_wildcard_quantifier(
        &mut self,
    ) -> Result<Option<(usize, Option<usize>)>, CommandError> {
        match self.peek() {
            Some('@') => {
                self.advance();
                Ok(Some((1, None)))
            }
            Some('{') => self.parse_brace_quantifier().map(Some),
            _ => Ok(None),
        }
    }
}

fn compact_concat(mut seq: Vec<Ast>) -> Ast {
    match seq.len() {
        0 => Ast::Empty,
        1 => seq.remove(0),
        _ => Ast::Concat(seq),
    }
}

// ---------------------------------------------------------------------------
// AST -> Bounded Thompson NFA Compiler
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum PatchTarget {
    Out(usize),
    Primary(usize),
    Secondary(usize),
}

struct Frag {
    start: usize,
    outs: Vec<PatchTarget>,
}

struct NfaBuilder {
    states: Vec<NfaState>,
}

impl NfaBuilder {
    fn compile(ast: &Ast, group_count: usize) -> Result<NfaProgram, CommandError> {
        let mut builder = Self {
            states: Vec::with_capacity(32),
        };
        let unanchored = builder.alloc(NfaState::Split {
            primary: UNPATCHED,
            secondary: UNPATCHED,
        })?;
        let start_match = builder.alloc(NfaState::StartMatch { out: UNPATCHED })?;
        let skip_any = builder.alloc(NfaState::SkipAny { out: unanchored })?;
        let frag = builder.compile_ast(ast)?;
        let match_state = builder.alloc(NfaState::Match)?;

        builder.patch(vec![PatchTarget::Primary(unanchored)], start_match);
        builder.patch(vec![PatchTarget::Secondary(unanchored)], skip_any);
        builder.patch(vec![PatchTarget::Out(start_match)], frag.start);
        builder.patch(frag.outs, match_state);

        Ok(NfaProgram {
            states: builder.states,
            start_state: unanchored,
            group_count,
        })
    }

    fn alloc(&mut self, state: NfaState) -> Result<usize, CommandError> {
        if self.states.len() >= MAX_REGEX_STATES {
            return Err(CommandError::BadRequest(format!(
                "compiled pattern exceeds maximum NFA state limit ({MAX_REGEX_STATES})"
            )));
        }
        let idx = self.states.len();
        self.states.push(state);
        Ok(idx)
    }

    fn patch(&mut self, targets: Vec<PatchTarget>, dest: usize) {
        for target in targets {
            match target {
                PatchTarget::Out(idx) => Self::set_out(&mut self.states[idx], dest),
                PatchTarget::Primary(idx) => {
                    if let NfaState::Split { primary, .. } = &mut self.states[idx] {
                        *primary = dest;
                    }
                }
                PatchTarget::Secondary(idx) => {
                    if let NfaState::Split { secondary, .. } = &mut self.states[idx] {
                        *secondary = dest;
                    }
                }
            }
        }
    }

    fn set_out(state: &mut NfaState, dest: usize) {
        match state {
            NfaState::StartMatch { out }
            | NfaState::SkipAny { out }
            | NfaState::Char { out, .. }
            | NfaState::Assert { out, .. }
            | NfaState::Jump { out }
            | NfaState::SaveStart { out, .. }
            | NfaState::SaveEnd { out, .. } => *out = dest,
            NfaState::Match | NfaState::Split { .. } => {}
        }
    }

    fn compile_ast(&mut self, ast: &Ast) -> Result<Frag, CommandError> {
        match ast {
            Ast::Empty => self.compile_empty(),
            Ast::Char(c) => self.compile_char(CharPred::Literal(*c)),
            Ast::AnyChar { include_newline } => self.compile_char(CharPred::Any {
                include_newline: *include_newline,
            }),
            Ast::Class(cls) => self.compile_char(CharPred::Class(cls.clone())),
            Ast::Assert(kind) => self.compile_assert(*kind),
            Ast::Concat(items) => self.compile_concat(items),
            Ast::Alt(branches) => self.compile_alt(branches),
            Ast::Group { group_idx, inner } => self.compile_group(*group_idx, inner),
            Ast::Repeat {
                inner,
                min,
                max,
                greedy,
            } => self.compile_repeat(inner, *min, *max, *greedy),
        }
    }

    fn compile_empty(&mut self) -> Result<Frag, CommandError> {
        let idx = self.alloc(NfaState::Jump { out: UNPATCHED })?;
        Ok(Frag {
            start: idx,
            outs: vec![PatchTarget::Out(idx)],
        })
    }

    fn compile_char(&mut self, pred: CharPred) -> Result<Frag, CommandError> {
        let idx = self.alloc(NfaState::Char {
            pred,
            out: UNPATCHED,
        })?;
        Ok(Frag {
            start: idx,
            outs: vec![PatchTarget::Out(idx)],
        })
    }

    fn compile_assert(&mut self, kind: AssertKind) -> Result<Frag, CommandError> {
        let idx = self.alloc(NfaState::Assert {
            kind,
            out: UNPATCHED,
        })?;
        Ok(Frag {
            start: idx,
            outs: vec![PatchTarget::Out(idx)],
        })
    }

    fn compile_concat(&mut self, items: &[Ast]) -> Result<Frag, CommandError> {
        let Some((first, rest)) = items.split_first() else {
            return self.compile_empty();
        };
        let mut acc = self.compile_ast(first)?;
        for item in rest {
            let next = self.compile_ast(item)?;
            acc = self.chain_frags(acc, next);
        }
        Ok(acc)
    }

    fn chain_frags(&mut self, left: Frag, right: Frag) -> Frag {
        self.patch(left.outs, right.start);
        Frag {
            start: left.start,
            outs: right.outs,
        }
    }

    fn compile_alt(&mut self, branches: &[Ast]) -> Result<Frag, CommandError> {
        let Some((first, rest)) = branches.split_first() else {
            return self.compile_empty();
        };
        let mut acc = self.compile_ast(first)?;
        for branch in rest {
            let right = self.compile_ast(branch)?;
            let split = self.alloc(NfaState::Split {
                primary: acc.start,
                secondary: right.start,
            })?;
            let mut outs = acc.outs;
            outs.extend(right.outs);
            acc = Frag { start: split, outs };
        }
        Ok(acc)
    }

    fn compile_group(
        &mut self,
        group_idx: Option<usize>,
        inner: &Ast,
    ) -> Result<Frag, CommandError> {
        let inner_frag = self.compile_ast(inner)?;
        let Some(group) = group_idx else {
            return Ok(inner_frag);
        };
        let save_start = self.alloc(NfaState::SaveStart {
            group,
            out: inner_frag.start,
        })?;
        let save_end = self.alloc(NfaState::SaveEnd {
            group,
            out: UNPATCHED,
        })?;
        self.patch(inner_frag.outs, save_end);
        Ok(Frag {
            start: save_start,
            outs: vec![PatchTarget::Out(save_end)],
        })
    }

    fn compile_repeat(
        &mut self,
        inner: &Ast,
        min: usize,
        max: Option<usize>,
        greedy: bool,
    ) -> Result<Frag, CommandError> {
        let Some(hi) = max else {
            let prefix_count = min.saturating_sub(1);
            let prefix = self.compile_fixed_copies(inner, prefix_count)?;
            let tail = self.compile_unbounded_tail(inner, min == 0, greedy)?;
            return Ok(match prefix {
                Some(pre) => self.chain_frags(pre, tail),
                None => tail,
            });
        };
        let prefix = self.compile_fixed_copies(inner, min)?;
        if hi <= min {
            return prefix.map_or_else(|| self.compile_empty(), Ok);
        }
        let tail = self.compile_optional_copies(inner, hi - min, greedy)?;
        Ok(match prefix {
            Some(pre) => self.chain_frags(pre, tail),
            None => tail,
        })
    }

    fn compile_fixed_copies(
        &mut self,
        inner: &Ast,
        count: usize,
    ) -> Result<Option<Frag>, CommandError> {
        if count == 0 {
            return Ok(None);
        }
        let mut acc = self.compile_ast(inner)?;
        for _ in 1..count {
            let next = self.compile_ast(inner)?;
            acc = self.chain_frags(acc, next);
        }
        Ok(Some(acc))
    }

    fn compile_unbounded_tail(
        &mut self,
        inner: &Ast,
        allow_zero: bool,
        greedy: bool,
    ) -> Result<Frag, CommandError> {
        let body = self.compile_ast(inner)?;
        let loop_split = self.alloc_priority_split(body.start, UNPATCHED, greedy)?;
        self.patch(body.outs, loop_split.split_idx);
        let plus_frag = Frag {
            start: body.start,
            outs: vec![loop_split.exit_patch],
        };
        if !allow_zero {
            return Ok(plus_frag);
        }
        let opt_split = self.alloc_priority_split(plus_frag.start, UNPATCHED, greedy)?;
        let mut outs = plus_frag.outs;
        outs.push(opt_split.exit_patch);
        Ok(Frag {
            start: opt_split.split_idx,
            outs,
        })
    }

    fn compile_optional_copies(
        &mut self,
        inner: &Ast,
        count: usize,
        greedy: bool,
    ) -> Result<Frag, CommandError> {
        let mut acc: Option<Frag> = None;
        for _ in 0..count {
            let body = self.compile_ast(inner)?;
            let split = self.alloc_priority_split(body.start, UNPATCHED, greedy)?;
            let mut outs = body.outs;
            outs.push(split.exit_patch);
            let opt = Frag {
                start: split.split_idx,
                outs,
            };
            acc = Some(match acc {
                Some(prev) => self.chain_frags(prev, opt),
                None => opt,
            });
        }
        acc.map_or_else(|| self.compile_empty(), Ok)
    }

    fn alloc_priority_split(
        &mut self,
        enter_target: usize,
        exit_target: usize,
        greedy: bool,
    ) -> Result<PrioritySplit, CommandError> {
        let (primary, secondary) = if greedy {
            (enter_target, exit_target)
        } else {
            (exit_target, enter_target)
        };
        let split_idx = self.alloc(NfaState::Split { primary, secondary })?;
        let exit_patch = if greedy {
            PatchTarget::Secondary(split_idx)
        } else {
            PatchTarget::Primary(split_idx)
        };
        Ok(PrioritySplit {
            split_idx,
            exit_patch,
        })
    }
}

struct PrioritySplit {
    split_idx: usize,
    exit_patch: PatchTarget,
}

// ---------------------------------------------------------------------------
// PikeVM Execution Engine (Bounded Linear-Time Simulation)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Thread {
    state: usize,
    match_start: usize,
    cap_start_mask: u16,
    cap_end_mask: u16,
    cap_starts: [usize; MAX_REGEX_GROUPS],
    cap_ends: [usize; MAX_REGEX_GROUPS],
}

impl Thread {
    const fn new(state: usize, match_start: usize) -> Self {
        Self {
            state,
            match_start,
            cap_start_mask: 0,
            cap_end_mask: 0,
            cap_starts: [0; MAX_REGEX_GROUPS],
            cap_ends: [0; MAX_REGEX_GROUPS],
        }
    }

    fn to_match(self, match_end: usize, group_count: usize) -> RegexSpanMatch {
        let mut captures = Vec::with_capacity(group_count);
        for g in 0..group_count {
            let bit = 1u16 << g;
            let cap = if (self.cap_end_mask & bit) != 0 && self.cap_starts[g] <= self.cap_ends[g] {
                Some((self.cap_starts[g], self.cap_ends[g]))
            } else {
                None
            };
            captures.push(cap);
        }
        RegexSpanMatch {
            start: self.match_start,
            end: match_end,
            captures,
        }
    }
}

struct PikeScratch {
    clist: Vec<Thread>,
    ready: Vec<Thread>,
    nlist: Vec<Thread>,
    stack: Vec<Thread>,
    visited_stamp: Vec<usize>,
    stamp: usize,
    scan_steps: usize,
}

impl PikeScratch {
    fn new(state_count: usize) -> Self {
        Self {
            clist: Vec::with_capacity(32),
            ready: Vec::with_capacity(32),
            nlist: Vec::with_capacity(32),
            stack: Vec::with_capacity(32),
            visited_stamp: vec![0; state_count],
            stamp: 0,
            scan_steps: 0,
        }
    }

    fn next_stamp(&mut self) -> usize {
        self.stamp = self.stamp.wrapping_add(1);
        if self.stamp == 0 {
            self.visited_stamp.fill(0);
            self.stamp = 1;
        }
        self.stamp
    }
}

struct PikeCtx<'a> {
    nfa: &'a NfaProgram,
    match_case: bool,
    haystack: &'a str,
    best_match: Option<RegexSpanMatch>,
    total_steps: &'a mut usize,
}

fn find_nfa_bounded(
    nfa: &NfaProgram,
    match_case: bool,
    haystack: &str,
    max_matches: usize,
    total_steps: &mut usize,
) -> Result<(Vec<RegexSpanMatch>, bool), CommandError> {
    let mut scratch = PikeScratch::new(nfa.states.len());
    let mut matches = Vec::new();
    let mut cursor = 0usize;

    loop {
        let Some(hit) =
            find_next_nfa_at(nfa, match_case, haystack, cursor, &mut scratch, total_steps)?
        else {
            return Ok((matches, false));
        };
        if matches.len() >= max_matches {
            return Ok((matches, true));
        }
        let is_empty = hit.start == hit.end;
        let match_end = hit.end;
        matches.push(hit);
        if is_empty {
            if match_end >= haystack.len() {
                return Ok((matches, false));
            }
            cursor = next_scalar_pos(haystack, match_end);
        } else {
            cursor = match_end;
        }
    }
}

fn find_next_nfa_at(
    nfa: &NfaProgram,
    match_case: bool,
    haystack: &str,
    search_start: usize,
    scratch: &mut PikeScratch,
    total_steps: &mut usize,
) -> Result<Option<RegexSpanMatch>, CommandError> {
    scratch.clist.clear();
    scratch
        .clist
        .push(Thread::new(nfa.start_state, search_start));
    let mut ctx = PikeCtx {
        nfa,
        match_case,
        haystack,
        best_match: None,
        total_steps,
    };

    if let Some(tail) = haystack.get(search_start..) {
        for (rel_pos, ch) in tail.char_indices() {
            let pos = search_start + rel_pos;
            step_pike_position(&mut ctx, pos, Some(ch), scratch)?;
            if scratch.clist.is_empty() {
                return Ok(ctx.best_match);
            }
        }
    }
    step_pike_position(&mut ctx, haystack.len(), None, scratch)?;
    Ok(ctx.best_match)
}

fn step_pike_position(
    ctx: &mut PikeCtx<'_>,
    pos: usize,
    current_char: Option<char>,
    scratch: &mut PikeScratch,
) -> Result<(), CommandError> {
    expand_epsilon(ctx.nfa, ctx.haystack, pos, scratch, ctx.total_steps)?;
    scratch.nlist.clear();
    for thread in &scratch.ready {
        bump_step(&mut scratch.scan_steps, ctx.total_steps)?;
        match &ctx.nfa.states[thread.state] {
            NfaState::Match => {
                ctx.best_match = Some(thread.to_match(pos, ctx.nfa.group_count));
                break;
            }
            NfaState::Char { pred, out }
                if current_char.is_some_and(|ch| pred.matches(ch, ctx.match_case)) =>
            {
                let mut next = *thread;
                next.state = *out;
                scratch.nlist.push(next);
            }
            NfaState::SkipAny { out } if current_char.is_some() => {
                let mut next = *thread;
                next.state = *out;
                scratch.nlist.push(next);
            }
            _ => {}
        }
    }
    scratch.clist.clear();
    std::mem::swap(&mut scratch.clist, &mut scratch.nlist);
    Ok(())
}

fn expand_epsilon(
    nfa: &NfaProgram,
    haystack: &str,
    pos: usize,
    scratch: &mut PikeScratch,
    total_steps: &mut usize,
) -> Result<(), CommandError> {
    let stamp = scratch.next_stamp();
    scratch.ready.clear();
    for i in 0..scratch.clist.len() {
        let thread = scratch.clist[i];
        scratch.stack.push(thread);
        while let Some(cur) = scratch.stack.pop() {
            bump_step(&mut scratch.scan_steps, total_steps)?;
            if scratch.visited_stamp[cur.state] == stamp {
                continue;
            }
            scratch.visited_stamp[cur.state] = stamp;
            dispatch_epsilon_state(nfa, haystack, pos, cur, scratch);
        }
    }
    Ok(())
}

fn dispatch_epsilon_state(
    nfa: &NfaProgram,
    haystack: &str,
    pos: usize,
    mut cur: Thread,
    scratch: &mut PikeScratch,
) {
    match nfa.states[cur.state] {
        NfaState::Match | NfaState::Char { .. } | NfaState::SkipAny { .. } => {
            scratch.ready.push(cur);
        }
        NfaState::StartMatch { out } => {
            cur.match_start = pos;
            cur.cap_start_mask = 0;
            cur.cap_end_mask = 0;
            cur.state = out;
            scratch.stack.push(cur);
        }
        NfaState::Jump { out } => {
            cur.state = out;
            scratch.stack.push(cur);
        }
        NfaState::Split { primary, secondary } => {
            let mut low = cur;
            low.state = secondary;
            cur.state = primary;
            scratch.stack.push(low);
            scratch.stack.push(cur);
        }
        NfaState::SaveStart { group, out } => {
            cur.cap_starts[group] = pos;
            cur.cap_start_mask |= 1u16 << group;
            cur.cap_end_mask &= !(1u16 << group);
            cur.state = out;
            scratch.stack.push(cur);
        }
        NfaState::SaveEnd { group, out } => {
            if (cur.cap_start_mask & (1u16 << group)) != 0 {
                cur.cap_ends[group] = pos;
                cur.cap_end_mask |= 1u16 << group;
            }
            cur.state = out;
            scratch.stack.push(cur);
        }
        NfaState::Assert { kind, out } => {
            if eval_assertion(kind, haystack, pos) {
                cur.state = out;
                scratch.stack.push(cur);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Literal Fast Path (Bounded)
// ---------------------------------------------------------------------------

fn find_literal_bounded(
    raw: &str,
    pattern_chars: &[char],
    match_case: bool,
    haystack: &str,
    max_matches: usize,
    total_steps: &mut usize,
) -> Result<(Vec<RegexSpanMatch>, bool), CommandError> {
    let mut scan_steps = 0usize;
    let mut matches = Vec::new();
    let mut cursor = 0usize;
    if match_case {
        while let Some(rel) = haystack.get(cursor..).and_then(|s| s.find(raw)) {
            bump_step(&mut scan_steps, total_steps)?;
            let start = cursor + rel;
            let end = start + raw.len();
            if matches.len() >= max_matches {
                return Ok((matches, true));
            }
            matches.push(RegexSpanMatch {
                start,
                end,
                captures: Vec::new(),
            });
            cursor = end;
        }
        return Ok((matches, false));
    }
    while cursor < haystack.len() {
        bump_step(&mut scan_steps, total_steps)?;
        if let Some(end) = literal_match_ci_at(
            haystack,
            cursor,
            pattern_chars,
            &mut scan_steps,
            total_steps,
        )? {
            if matches.len() >= max_matches {
                return Ok((matches, true));
            }
            matches.push(RegexSpanMatch {
                start: cursor,
                end,
                captures: Vec::new(),
            });
            cursor = end;
        } else {
            cursor = next_scalar_pos(haystack, cursor);
        }
    }
    Ok((matches, false))
}

fn literal_match_ci_at(
    haystack: &str,
    start: usize,
    pattern_chars: &[char],
    scan_steps: &mut usize,
    total_steps: &mut usize,
) -> Result<Option<usize>, CommandError> {
    let mut pos = start;
    for &expected in pattern_chars {
        bump_step(scan_steps, total_steps)?;
        let Some(actual) = next_char_at(haystack, pos) else {
            return Ok(None);
        };
        if !chars_match(expected, actual, false) {
            return Ok(None);
        }
        pos += actual.len_utf8();
    }
    Ok(Some(pos))
}

#[cfg(test)]
mod tests {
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
        let anchored =
            CompiledRegex::compile(r"^(?:foo|bar)\B", FindMatchMode::Regex, true).unwrap();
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
        let names =
            CompiledRegex::compile(r"(Smith), (Jane)", FindMatchMode::Wildcard, true).unwrap();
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
        let complex =
            CompiledRegex::compile(r"(a|b|c|d){20}z", FindMatchMode::Regex, true).unwrap();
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
}
