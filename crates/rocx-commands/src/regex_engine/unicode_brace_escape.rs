use super::{
    AssertKind, Ast, CharClass, ClassItem, ClassToken, CommandError, EscapeResult, FindMatchMode,
    MAX_REGEX_AST_DEPTH, MAX_REGEX_GROUPS, MAX_REGEX_QUANTIFIER_BOUND, Parser, compact_concat,
};

impl<'a> Parser<'a> {
    pub(super) const fn new(src: &'a str, mode: FindMatchMode) -> Self {
        Self {
            src,
            pos: 0,
            mode,
            group_count: 0,
        }
    }

    pub(super) fn peek(&self) -> Option<char> {
        self.src.get(self.pos..)?.chars().next()
    }

    pub(super) fn advance(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    pub(super) fn eat(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.pos += expected.len_utf8();
            true
        } else {
            false
        }
    }

    pub(super) fn alloc_group(&mut self) -> Result<usize, CommandError> {
        if self.group_count >= MAX_REGEX_GROUPS {
            return Err(CommandError::BadRequest(format!(
                "capture group count exceeds maximum ({MAX_REGEX_GROUPS})"
            )));
        }
        let idx = self.group_count;
        self.group_count += 1;
        Ok(idx)
    }

    pub(super) fn check_depth(depth: usize) -> Result<(), CommandError> {
        if depth > MAX_REGEX_AST_DEPTH {
            return Err(CommandError::BadRequest(format!(
                "pattern nesting depth exceeds maximum ({MAX_REGEX_AST_DEPTH})"
            )));
        }
        Ok(())
    }

    pub(super) fn parse(&mut self) -> Result<Ast, CommandError> {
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

    pub(super) fn parse_regex_alt(&mut self, depth: usize) -> Result<Ast, CommandError> {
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

    pub(super) fn parse_regex_concat(&mut self, depth: usize) -> Result<Ast, CommandError> {
        let mut seq = Vec::new();
        while let Some(ch) = self.peek() {
            if matches!(ch, '|' | ')') {
                break;
            }
            seq.push(self.parse_regex_quantified(depth)?);
        }
        Ok(compact_concat(seq))
    }

    pub(super) fn parse_regex_quantified(&mut self, depth: usize) -> Result<Ast, CommandError> {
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

    pub(super) fn parse_regex_group(&mut self, depth: usize) -> Result<Ast, CommandError> {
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

    pub(super) fn parse_regex_quantifier(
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

    pub(super) fn parse_brace_quantifier(
        &mut self,
    ) -> Result<(usize, Option<usize>), CommandError> {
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

    pub(super) fn parse_quantifier_number(&mut self) -> Result<usize, CommandError> {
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

    pub(super) fn parse_regex_escape_ast(&mut self) -> Result<Ast, CommandError> {
        match self.parse_regex_escape(false)? {
            EscapeResult::Char(c) => Ok(Ast::Char(c)),
            EscapeResult::Assert(kind) => Ok(Ast::Assert(kind)),
            EscapeResult::Class(item) => Ok(Ast::Class(CharClass {
                negated: false,
                items: vec![item],
            })),
        }
    }

    pub(super) fn parse_regex_escape(
        &mut self,
        in_class: bool,
    ) -> Result<EscapeResult, CommandError> {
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

    pub(super) fn parse_hex_escape(&mut self) -> Result<char, CommandError> {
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

    pub(super) fn parse_unicode_brace_escape(&mut self) -> Result<char, CommandError> {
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

    pub(super) fn parse_char_class(
        &mut self,
        wildcard_mode: bool,
    ) -> Result<CharClass, CommandError> {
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

    pub(super) fn parse_next_class_item(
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

    pub(super) fn next_is_closing_bracket(&self) -> bool {
        self.src.get(self.pos + 1..).and_then(|s| s.chars().next()) == Some(']')
    }

    pub(super) fn parse_class_range(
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

    pub(super) fn parse_class_token(
        &mut self,
        wildcard_mode: bool,
    ) -> Result<ClassToken, CommandError> {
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

    pub(super) fn parse_wildcard_seq(&mut self, depth: usize) -> Result<Ast, CommandError> {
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

    pub(super) fn parse_wildcard_quantified(&mut self, depth: usize) -> Result<Ast, CommandError> {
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

    pub(super) fn parse_wildcard_group(&mut self, depth: usize) -> Result<Ast, CommandError> {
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

    pub(super) fn parse_wildcard_quantifier(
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
