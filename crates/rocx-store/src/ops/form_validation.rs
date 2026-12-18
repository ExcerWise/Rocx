//! Pure linear-time client-side form field validation and bounded PikeVM regex engine.

use rocx_contracts::FormValidationRule;

/// Maximum UTF-8 byte length permitted for form field input values.
pub const MAX_FORM_INPUT_BYTES: usize = 2_048;

const MAX_NFA_STATES: usize = 2_048;
const MAX_REGEX_DEPTH: usize = 32;
const MAX_REPEAT_COUNT: usize = 256;

/// Validates `value` against `required` and `rule` in bounded linear time (ReDoS-proof).
pub fn validate_form_field_value(
    rule: &FormValidationRule,
    required: bool,
    value: &str,
) -> Result<(), String> {
    if value.len() > MAX_FORM_INPUT_BYTES {
        return Err(format!(
            "form value ({} bytes) exceeds {MAX_FORM_INPUT_BYTES} bytes",
            value.len()
        ));
    }
    rule.validate().map_err(|e| e.to_string())?;

    if value.trim().is_empty() {
        if required {
            return Err("this field is required".to_owned());
        }
        if value.is_empty() {
            return Ok(());
        }
        if matches!(rule, FormValidationRule::None) {
            return Ok(());
        }
    }

    match rule {
        FormValidationRule::None => Ok(()),
        FormValidationRule::Email => validate_email(value.trim()),
        FormValidationRule::Phone => validate_phone(value.trim()),
        FormValidationRule::PostalCode(country) => country
            .accepts(value.trim())
            .then_some(())
            .ok_or_else(|| format!("{}: {}", country.details().1, country.details().3)),
        FormValidationRule::ZipCode => validate_zip_code(value.trim()),
        FormValidationRule::NumberRange { min, max } => {
            validate_number_range(*min, *max, value.trim())
        }
        FormValidationRule::Regex { pattern, message } => {
            let prog = compile_bounded_regex(pattern)?;
            if nfa_full_match(&prog, value) {
                Ok(())
            } else {
                Err(message
                    .clone()
                    .unwrap_or_else(|| "value does not match required pattern".to_owned()))
            }
        }
    }
}

/// Verifies that a [`FormValidationRule`] is well-formed (including regex syntax/state budget).
pub(crate) fn validate_form_rule_definition(rule: &FormValidationRule) -> Result<(), String> {
    rule.validate().map_err(|e| e.to_string())?;
    if let FormValidationRule::Regex { pattern, .. } = rule {
        let _ = compile_bounded_regex(pattern)?;
    }
    Ok(())
}

fn validate_email(s: &str) -> Result<(), String> {
    if s.is_empty() || s.len() > 254 || s.chars().any(char::is_whitespace) {
        return Err("invalid email address".to_owned());
    }
    let Some((local, domain)) = s.split_once('@') else {
        return Err("email must contain `@`".to_owned());
    };
    if local.is_empty()
        || local.len() > 64
        || local.starts_with('.')
        || local.ends_with('.')
        || local.contains("..")
        || !local.bytes().all(is_valid_email_local_byte)
    {
        return Err("invalid email local part".to_owned());
    }
    if !is_valid_email_domain(domain) {
        return Err("invalid email domain".to_owned());
    }
    Ok(())
}

const fn is_valid_email_local_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'/'
                | b'='
                | b'?'
                | b'^'
                | b'_'
                | b'`'
                | b'{'
                | b'|'
                | b'}'
                | b'~'
                | b'.'
        )
}

fn is_valid_email_domain(domain: &str) -> bool {
    if domain.is_empty()
        || domain.len() > 253
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.contains("..")
        || !domain.contains('.')
    {
        return false;
    }
    let mut last_label = "";
    for label in domain.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return false;
        }
        last_label = label;
    }
    last_label.len() >= 2 && last_label.bytes().any(|b| b.is_ascii_alphabetic())
}

fn validate_phone(s: &str) -> Result<(), String> {
    if s.is_empty() {
        return Err("invalid phone number".to_owned());
    }
    let mut digits = 0usize;
    let mut open_paren = false;
    for (idx, ch) in s.chars().enumerate() {
        match ch {
            '0'..='9' => digits += 1,
            '+' if idx == 0 => {}
            '(' if !open_paren => open_paren = true,
            ')' if open_paren => open_paren = false,
            ' ' | '-' | '.' => {}
            _ => return Err("phone number contains invalid characters".to_owned()),
        }
    }
    if open_paren {
        return Err("unclosed parenthesis in phone number".to_owned());
    }
    if !(7..=15).contains(&digits) {
        return Err("phone number must contain between 7 and 15 digits".to_owned());
    }
    Ok(())
}

fn validate_zip_code(s: &str) -> Result<(), String> {
    if !(4..=10).contains(&s.len()) {
        return Err("invalid postal / ZIP code length".to_owned());
    }
    if let Some((left, right)) = s.split_once('-') {
        let valid_hyphen = !right.contains('-')
            && ((left.len() == 5 && right.len() == 4)
                || (left.len() == 3 && right.len() == 4)
                || (left.len() == 4 && right.len() == 3))
            && left.bytes().all(|b| b.is_ascii_digit())
            && right.bytes().all(|b| b.is_ascii_digit());
        return if valid_hyphen {
            Ok(())
        } else {
            Err("invalid hyphenated postal / ZIP code".to_owned())
        };
    }
    if let Some((left, right)) = s.split_once(' ') {
        let valid_spaced = (5..=9).contains(&s.len())
            && !right.contains(' ')
            && left.len() >= 2
            && right.len() >= 2
            && left.bytes().all(|b| b.is_ascii_alphanumeric())
            && right.bytes().all(|b| b.is_ascii_alphanumeric())
            && s.bytes().filter(u8::is_ascii_digit).count() >= 2;
        return if valid_spaced {
            Ok(())
        } else {
            Err("invalid postal / ZIP code".to_owned())
        };
    }
    if s.bytes().all(|b| b.is_ascii_digit()) {
        if (4..=6).contains(&s.len()) {
            return Ok(());
        }
        return Err("numeric postal / ZIP code must be 4 to 6 digits".to_owned());
    }
    let digits = s.bytes().filter(u8::is_ascii_digit).count();
    let letters = s.bytes().filter(u8::is_ascii_alphabetic).count();
    if (4..=8).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_alphanumeric())
        && digits >= 2
        && letters >= 1
    {
        Ok(())
    } else {
        Err("invalid postal / ZIP code".to_owned())
    }
}

fn validate_number_range(min: Option<f64>, max: Option<f64>, s: &str) -> Result<(), String> {
    let val: f64 = s
        .parse()
        .map_err(|_| "value must be a valid finite number".to_owned())?;
    if !val.is_finite() {
        return Err("value must be finite".to_owned());
    }
    if let Some(lo) = min
        && val < lo
    {
        return Err(format!("value {val} must be >= {lo}"));
    }
    if let Some(hi) = max
        && val > hi
    {
        return Err(format!("value {val} must be <= {hi}"));
    }
    Ok(())
}

#[derive(Debug, Clone)]
enum RegexAst {
    Empty,
    Char(char),
    Any,
    Class {
        ranges: Vec<(char, char)>,
        negated: bool,
    },
    StartAnchor,
    EndAnchor,
    Seq(Vec<RegexAst>),
    Alt(Vec<RegexAst>),
    Repeat {
        inner: Box<RegexAst>,
        min: usize,
        max: Option<usize>,
    },
}

struct RegexParser {
    chars: Vec<char>,
    pos: usize,
}

impl RegexParser {
    fn new(pattern: &str) -> Self {
        Self {
            chars: pattern.chars().collect(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        Some(ch)
    }

    fn parse_alt(&mut self, depth: usize) -> Result<RegexAst, String> {
        if depth > MAX_REGEX_DEPTH {
            return Err("regex nesting depth exceeds limit".to_owned());
        }
        let mut branches = vec![self.parse_seq(depth)?];
        while self.peek() == Some('|') {
            self.pos += 1;
            branches.push(self.parse_seq(depth)?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap_or(RegexAst::Empty))
        } else {
            Ok(RegexAst::Alt(branches))
        }
    }

    fn parse_seq(&mut self, depth: usize) -> Result<RegexAst, String> {
        let mut items = Vec::new();
        while let Some(ch) = self.peek() {
            if matches!(ch, '|' | ')') {
                break;
            }
            let atom = self.parse_atom(depth)?;
            items.push(self.parse_quantifier(atom)?);
        }
        match items.len() {
            0 => Ok(RegexAst::Empty),
            1 => Ok(items.pop().unwrap_or(RegexAst::Empty)),
            _ => Ok(RegexAst::Seq(items)),
        }
    }

    fn parse_atom(&mut self, depth: usize) -> Result<RegexAst, String> {
        let ch = self
            .next()
            .ok_or_else(|| "unexpected end of regex".to_owned())?;
        match ch {
            '^' => Ok(RegexAst::StartAnchor),
            '$' => Ok(RegexAst::EndAnchor),
            '.' => Ok(RegexAst::Any),
            '(' => self.parse_group(depth),
            '[' => self.parse_class(),
            '\\' => self.parse_escape(),
            '*' | '+' | '?' | '{' => Err(format!("unexpected quantifier `{ch}`")),
            other => Ok(RegexAst::Char(other)),
        }
    }

    fn parse_group(&mut self, depth: usize) -> Result<RegexAst, String> {
        if self.chars.get(self.pos..self.pos + 2) == Some(&['?', ':']) {
            self.pos += 2;
        }
        let inner = self.parse_alt(depth + 1)?;
        if self.next() != Some(')') {
            return Err("unclosed `(` in regex".to_owned());
        }
        Ok(inner)
    }

    fn parse_escape(&mut self) -> Result<RegexAst, String> {
        let esc = self
            .next()
            .ok_or_else(|| "trailing `\\` in regex".to_owned())?;
        Ok(match esc {
            'd' => RegexAst::Class {
                ranges: vec![('0', '9')],
                negated: false,
            },
            'D' => RegexAst::Class {
                ranges: vec![('0', '9')],
                negated: true,
            },
            'w' => RegexAst::Class {
                ranges: word_ranges(),
                negated: false,
            },
            'W' => RegexAst::Class {
                ranges: word_ranges(),
                negated: true,
            },
            's' => RegexAst::Class {
                ranges: space_ranges(),
                negated: false,
            },
            'S' => RegexAst::Class {
                ranges: space_ranges(),
                negated: true,
            },
            'n' => RegexAst::Char('\n'),
            'r' => RegexAst::Char('\r'),
            't' => RegexAst::Char('\t'),
            other => RegexAst::Char(other),
        })
    }

    fn parse_class(&mut self) -> Result<RegexAst, String> {
        let negated = if self.peek() == Some('^') {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut ranges = Vec::new();
        let mut first = true;
        while let Some(ch) = self.next() {
            if ch == ']' && !first {
                return Ok(RegexAst::Class { ranges, negated });
            }
            first = false;
            if ch == '\\' {
                self.push_class_escape(&mut ranges)?;
                continue;
            }
            if self.peek() == Some('-') && self.chars.get(self.pos + 1).is_some_and(|&c| c != ']') {
                self.pos += 1;
                let end_ch = self.next_class_bound()?;
                if ch > end_ch {
                    return Err("inverted character range in regex".to_owned());
                }
                ranges.push((ch, end_ch));
            } else {
                ranges.push((ch, ch));
            }
        }
        Err("unclosed `[` in regex".to_owned())
    }

    fn next_class_bound(&mut self) -> Result<char, String> {
        let ch = self
            .next()
            .ok_or_else(|| "unclosed `[` in regex".to_owned())?;
        if ch != '\\' {
            return Ok(ch);
        }
        let esc = self
            .next()
            .ok_or_else(|| "trailing `\\` in character class".to_owned())?;
        Ok(match esc {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            other => other,
        })
    }

    fn push_class_escape(&mut self, ranges: &mut Vec<(char, char)>) -> Result<(), String> {
        let esc = self
            .next()
            .ok_or_else(|| "trailing `\\` in character class".to_owned())?;
        match esc {
            'd' => ranges.push(('0', '9')),
            'w' => ranges.extend(word_ranges()),
            's' => ranges.extend(space_ranges()),
            'n' => ranges.push(('\n', '\n')),
            'r' => ranges.push(('\r', '\r')),
            't' => ranges.push(('\t', '\t')),
            other => ranges.push((other, other)),
        }
        Ok(())
    }

    fn parse_quantifier(&mut self, atom: RegexAst) -> Result<RegexAst, String> {
        let (min, max) = match self.peek() {
            Some('*') => {
                self.pos += 1;
                (0, None)
            }
            Some('+') => {
                self.pos += 1;
                (1, None)
            }
            Some('?') => {
                self.pos += 1;
                (0, Some(1))
            }
            Some('{') => self.parse_braced_repeat()?,
            _ => return Ok(atom),
        };
        if self.peek() == Some('?') {
            self.pos += 1;
        }
        Ok(RegexAst::Repeat {
            inner: Box::new(atom),
            min,
            max,
        })
    }

    fn parse_braced_repeat(&mut self) -> Result<(usize, Option<usize>), String> {
        self.pos += 1;
        let min = self.parse_repeat_uint()?;
        let max = match self.next() {
            Some('}') => Some(min),
            Some(',') => {
                if self.peek() == Some('}') {
                    self.pos += 1;
                    None
                } else {
                    let hi = self.parse_repeat_uint()?;
                    if self.next() != Some('}') {
                        return Err("unclosed `{m,n}` quantifier".to_owned());
                    }
                    if hi < min {
                        return Err("inverted `{m,n}` quantifier".to_owned());
                    }
                    Some(hi)
                }
            }
            _ => return Err("malformed `{m,n}` quantifier".to_owned()),
        };
        Ok((min, max))
    }

    fn parse_repeat_uint(&mut self) -> Result<usize, String> {
        let start = self.pos;
        let mut val = 0usize;
        while let Some(ch) = self.peek()
            && ch.is_ascii_digit()
        {
            self.pos += 1;
            let d = (ch as u8 - b'0') as usize;
            val = val.saturating_mul(10).saturating_add(d);
            if val > MAX_REPEAT_COUNT {
                return Err(format!("quantifier count exceeds {MAX_REPEAT_COUNT}"));
            }
        }
        if self.pos == start {
            return Err("expected repeat count in `{...}`".to_owned());
        }
        Ok(val)
    }
}

fn word_ranges() -> Vec<(char, char)> {
    vec![('0', '9'), ('A', 'Z'), ('_', '_'), ('a', 'z')]
}

fn space_ranges() -> Vec<(char, char)> {
    vec![(' ', ' '), ('\t', '\t'), ('\n', '\n'), ('\r', '\r')]
}

#[derive(Debug, Clone)]
enum NfaInst {
    Char(char, usize),
    Any(usize),
    Class {
        ranges: Vec<(char, char)>,
        negated: bool,
        next: usize,
    },
    StartAnchor(usize),
    EndAnchor(usize),
    Split(usize, usize),
    Jump(usize),
    Match,
}

struct NfaCompiler {
    insts: Vec<NfaInst>,
}

impl NfaCompiler {
    fn new() -> Self {
        Self { insts: Vec::new() }
    }

    fn push(&mut self, inst: NfaInst) -> Result<usize, String> {
        if self.insts.len() >= MAX_NFA_STATES {
            return Err("regex complexity exceeds NFA state limit".to_owned());
        }
        let idx = self.insts.len();
        self.insts.push(inst);
        Ok(idx)
    }

    fn patch(&mut self, exits: Vec<usize>, target: usize) {
        for idx in exits {
            match &mut self.insts[idx] {
                NfaInst::Char(_, next)
                | NfaInst::Any(next)
                | NfaInst::Class { next, .. }
                | NfaInst::StartAnchor(next)
                | NfaInst::EndAnchor(next)
                | NfaInst::Jump(next) => *next = target,
                NfaInst::Split(_, right) => *right = target,
                NfaInst::Match => {}
            }
        }
    }

    fn compile_node(&mut self, ast: &RegexAst) -> Result<(usize, Vec<usize>), String> {
        match ast {
            RegexAst::Empty => {
                let j = self.push(NfaInst::Jump(usize::MAX))?;
                Ok((j, vec![j]))
            }
            RegexAst::Char(ch) => {
                let s = self.push(NfaInst::Char(*ch, usize::MAX))?;
                Ok((s, vec![s]))
            }
            RegexAst::Any => {
                let s = self.push(NfaInst::Any(usize::MAX))?;
                Ok((s, vec![s]))
            }
            RegexAst::Class { ranges, negated } => {
                let s = self.push(NfaInst::Class {
                    ranges: ranges.clone(),
                    negated: *negated,
                    next: usize::MAX,
                })?;
                Ok((s, vec![s]))
            }
            RegexAst::StartAnchor => {
                let s = self.push(NfaInst::StartAnchor(usize::MAX))?;
                Ok((s, vec![s]))
            }
            RegexAst::EndAnchor => {
                let s = self.push(NfaInst::EndAnchor(usize::MAX))?;
                Ok((s, vec![s]))
            }
            RegexAst::Seq(items) => self.compile_seq(items),
            RegexAst::Alt(branches) => self.compile_alt(branches),
            RegexAst::Repeat { inner, min, max } => self.compile_repeat(inner, *min, *max),
        }
    }

    fn compile_seq(&mut self, items: &[RegexAst]) -> Result<(usize, Vec<usize>), String> {
        let Some((first, rest)) = items.split_first() else {
            return self.compile_node(&RegexAst::Empty);
        };
        let (start, mut exits) = self.compile_node(first)?;
        for item in rest {
            let (next_start, next_exits) = self.compile_node(item)?;
            self.patch(exits, next_start);
            exits = next_exits;
        }
        Ok((start, exits))
    }

    fn compile_alt(&mut self, branches: &[RegexAst]) -> Result<(usize, Vec<usize>), String> {
        let Some((first, rest)) = branches.split_first() else {
            return self.compile_node(&RegexAst::Empty);
        };
        let (mut cur_start, mut cur_exits) = self.compile_node(first)?;
        for branch in rest {
            let (b_start, b_exits) = self.compile_node(branch)?;
            let split = self.push(NfaInst::Split(cur_start, b_start))?;
            cur_start = split;
            cur_exits.extend(b_exits);
        }
        Ok((cur_start, cur_exits))
    }

    fn compile_repeat(
        &mut self,
        inner: &RegexAst,
        min: usize,
        max: Option<usize>,
    ) -> Result<(usize, Vec<usize>), String> {
        let mut parts: Vec<(usize, Vec<usize>)> = Vec::new();
        for _ in 0..min {
            parts.push(self.compile_node(inner)?);
        }
        match max {
            None => {
                let (body_start, body_exits) = self.compile_node(inner)?;
                let split = self.push(NfaInst::Split(body_start, usize::MAX))?;
                self.patch(body_exits, split);
                parts.push((split, vec![split]));
            }
            Some(hi) => {
                for _ in min..hi {
                    let (body_start, mut body_exits) = self.compile_node(inner)?;
                    let split = self.push(NfaInst::Split(body_start, usize::MAX))?;
                    body_exits.push(split);
                    parts.push((split, body_exits));
                }
            }
        }
        if parts.is_empty() {
            return self.compile_node(&RegexAst::Empty);
        }
        let mut iter = parts.into_iter();
        let (start, mut exits) = iter.next().unwrap_or((0, Vec::new()));
        for (next_start, next_exits) in iter {
            self.patch(exits, next_start);
            exits = next_exits;
        }
        Ok((start, exits))
    }
}

fn compile_bounded_regex(pattern: &str) -> Result<Vec<NfaInst>, String> {
    if pattern.is_empty() || pattern.len() > FormValidationRule::MAX_REGEX_BYTES {
        return Err("regex pattern length out of range".to_owned());
    }
    let mut parser = RegexParser::new(pattern);
    let ast = parser.parse_alt(0)?;
    if parser.pos != parser.chars.len() {
        return Err("unexpected trailing `)` in regex".to_owned());
    }
    let mut compiler = NfaCompiler::new();
    let (start, exits) = compiler.compile_node(&ast)?;
    let match_pc = compiler.push(NfaInst::Match)?;
    compiler.patch(exits, match_pc);
    if start != 0 {
        let mut shifted = Vec::with_capacity(compiler.insts.len() + 1);
        shifted.push(NfaInst::Jump(start + 1));
        for inst in compiler.insts {
            shifted.push(shift_inst(inst, 1));
        }
        return Ok(shifted);
    }
    Ok(compiler.insts)
}

fn shift_inst(inst: NfaInst, delta: usize) -> NfaInst {
    match inst {
        NfaInst::Char(c, n) => NfaInst::Char(c, n.saturating_add(delta)),
        NfaInst::Any(n) => NfaInst::Any(n.saturating_add(delta)),
        NfaInst::Class {
            ranges,
            negated,
            next,
        } => NfaInst::Class {
            ranges,
            negated,
            next: next.saturating_add(delta),
        },
        NfaInst::StartAnchor(n) => NfaInst::StartAnchor(n.saturating_add(delta)),
        NfaInst::EndAnchor(n) => NfaInst::EndAnchor(n.saturating_add(delta)),
        NfaInst::Split(a, b) => NfaInst::Split(a.saturating_add(delta), b.saturating_add(delta)),
        NfaInst::Jump(n) => NfaInst::Jump(n.saturating_add(delta)),
        NfaInst::Match => NfaInst::Match,
    }
}

fn class_matches(ranges: &[(char, char)], negated: bool, ch: char) -> bool {
    let hit = ranges.iter().any(|&(lo, hi)| ch >= lo && ch <= hi);
    if negated { !hit } else { hit }
}

fn add_epsilon_closure(
    prog: &[NfaInst],
    start_pc: usize,
    pos: usize,
    total_chars: usize,
    visited: &mut [u32],
    gen_id: u32,
    out: &mut Vec<usize>,
) {
    let mut stack = vec![start_pc];
    while let Some(pc) = stack.pop() {
        let Some(vis) = visited.get_mut(pc) else {
            continue;
        };
        if *vis == gen_id {
            continue;
        }
        *vis = gen_id;
        match &prog[pc] {
            NfaInst::Jump(t) => stack.push(*t),
            NfaInst::Split(a, b) => {
                stack.push(*b);
                stack.push(*a);
            }
            NfaInst::StartAnchor(t) => {
                if pos == 0 {
                    stack.push(*t);
                }
            }
            NfaInst::EndAnchor(t) => {
                if pos == total_chars {
                    stack.push(*t);
                }
            }
            NfaInst::Char(_, _) | NfaInst::Any(_) | NfaInst::Class { .. } | NfaInst::Match => {
                out.push(pc);
            }
        }
    }
}

fn nfa_full_match(prog: &[NfaInst], input: &str) -> bool {
    let chars: Vec<char> = input.chars().collect();
    let total = chars.len();
    let mut visited = vec![0u32; prog.len()];
    let mut gen_id = 1u32;
    let mut curr = Vec::new();
    let mut next = Vec::new();

    add_epsilon_closure(prog, 0, 0, total, &mut visited, gen_id, &mut curr);
    for (idx, ch) in chars.into_iter().enumerate() {
        gen_id = gen_id.wrapping_add(1).max(1);
        next.clear();
        for &pc in &curr {
            match &prog[pc] {
                NfaInst::Char(expected, target) if *expected == ch => {
                    add_epsilon_closure(
                        prog,
                        *target,
                        idx + 1,
                        total,
                        &mut visited,
                        gen_id,
                        &mut next,
                    );
                }
                NfaInst::Any(target) if ch != '\n' && ch != '\r' => {
                    add_epsilon_closure(
                        prog,
                        *target,
                        idx + 1,
                        total,
                        &mut visited,
                        gen_id,
                        &mut next,
                    );
                }
                NfaInst::Class {
                    ranges,
                    negated,
                    next: target,
                } if class_matches(ranges, *negated, ch) => {
                    add_epsilon_closure(
                        prog,
                        *target,
                        idx + 1,
                        total,
                        &mut visited,
                        gen_id,
                        &mut next,
                    );
                }
                _ => {}
            }
        }
        std::mem::swap(&mut curr, &mut next);
        if curr.is_empty() {
            return false;
        }
    }
    curr.iter().any(|&pc| matches!(prog[pc], NfaInst::Match))
}
