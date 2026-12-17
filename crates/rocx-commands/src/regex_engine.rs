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

mod unicode_brace_escape;

mod literal_bounded;
pub use self::literal_bounded::expand_replacement_template;
use self::literal_bounded::{
    chars_match, compact_concat, find_literal_bounded, find_nfa_bounded, is_word_char,
    range_matches, total_step_budget_error, validate_pattern_bounds,
};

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

#[cfg(test)]
mod tests;
