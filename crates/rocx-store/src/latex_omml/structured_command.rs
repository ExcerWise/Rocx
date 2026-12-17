use super::{
    ACCENTS, BorderBoxKind, ENVIRONMENTS, ESCAPED_DELIMITERS, LIMIT_FUNCTIONS, LatexError,
    MATH_FUNCTIONS, MAX_LATEX_DEPTH, MAX_LATEX_NODES, MathNode, MathRunStyle, NARY_OPS, Parser,
    PhantomKind, RunFormat, StopKind, UNESCAPED_DELIMITERS, err_at, lookup_symbol_unicode,
    parse_latex_color, wrap_matrix_delimiter,
};

impl<'a> Parser<'a> {
    pub(super) fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            nodes: 0,
        }
    }

    pub(super) fn bump_node(&mut self, offset: usize) -> Result<(), LatexError> {
        self.nodes += 1;
        if self.nodes > MAX_LATEX_NODES {
            return Err(err_at(
                offset,
                format!("LaTeX expression exceeds maximum node budget ({MAX_LATEX_NODES})"),
            ));
        }
        Ok(())
    }

    pub(super) fn check_depth(depth: usize, offset: usize) -> Result<(), LatexError> {
        if depth > MAX_LATEX_DEPTH {
            return Err(err_at(
                offset,
                format!("LaTeX nesting depth exceeds maximum ({MAX_LATEX_DEPTH})"),
            ));
        }
        Ok(())
    }

    pub(super) fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    pub(super) fn peek_char(&self) -> Option<char> {
        self.rest().chars().next()
    }

    pub(super) fn next_char(&mut self) -> Option<char> {
        let ch = self.peek_char()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    pub(super) fn skip_ws(&mut self) {
        while let Some(ch) = self.peek_char() {
            if ch.is_whitespace() {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    pub(super) fn peek_command_name(&self) -> Option<&'a str> {
        let rest = self.rest().strip_prefix('\\')?;
        let mut len = 0usize;
        for ch in rest.chars() {
            if ch.is_ascii_alphabetic() {
                len += ch.len_utf8();
            } else {
                break;
            }
        }
        if len > 0 {
            Some(&rest[..len])
        } else {
            rest.chars().next().map(|c| &rest[..c.len_utf8()])
        }
    }

    pub(super) fn read_command_name(&mut self) -> Option<(&'a str, usize)> {
        if !self.rest().starts_with('\\') {
            return None;
        }
        let start = self.pos;
        self.pos += 1;
        let rest = self.rest();
        let mut len = 0usize;
        for ch in rest.chars() {
            if ch.is_ascii_alphabetic() {
                len += ch.len_utf8();
            } else {
                break;
            }
        }
        if len > 0 {
            let name = &rest[..len];
            self.pos += len;
            Some((name, start))
        } else if let Some(ch) = rest.chars().next() {
            let name = &rest[..ch.len_utf8()];
            self.pos += ch.len_utf8();
            Some((name, start))
        } else {
            None
        }
    }

    pub(super) fn at_stop(&self, stop: StopKind<'_>) -> bool {
        let rest = self.rest();
        if rest.is_empty() {
            return matches!(stop, StopKind::Eof);
        }
        match stop {
            StopKind::Eof => false,
            StopKind::CloseBrace => rest.starts_with('}'),
            StopKind::RightDelim => matches!(self.peek_command_name(), Some("right" | "middle")),
            StopKind::CellDelim(_) => {
                rest.starts_with('&')
                    || rest.starts_with(r"\\")
                    || matches!(self.peek_command_name(), Some("end"))
            }
        }
    }

    pub(super) fn parse_sequence(
        &mut self,
        depth: usize,
        mut fmt: RunFormat,
        stop: StopKind<'_>,
    ) -> Result<Vec<MathNode>, LatexError> {
        Self::check_depth(depth, self.pos)?;
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.at_stop(stop) {
                break;
            }
            if self.rest().is_empty() {
                return Err(self.unexpected_eof_err(stop));
            }
            if self.peek_command_name() == Some("color")
                && let Some(new_fmt) = self.try_parse_color_declaration(fmt)?
            {
                fmt = new_fmt;
                continue;
            }
            let item = self.parse_scripted_atom(depth, fmt)?;
            if let Some(handled) = self.try_attach_prescript(&mut items, item, depth, fmt)? {
                items.push(handled);
            }
        }
        Ok(items)
    }

    pub(super) fn try_parse_color_declaration(
        &mut self,
        fmt: RunFormat,
    ) -> Result<Option<RunFormat>, LatexError> {
        let saved_pos = self.pos;
        let saved_nodes = self.nodes;
        let Some((cmd, start)) = self.read_command_name() else {
            return Ok(None);
        };
        if cmd != "color" {
            self.pos = saved_pos;
            return Ok(None);
        }
        let color_name = self.read_braced_ident("color")?;
        let rgb = parse_latex_color(&color_name)
            .ok_or_else(|| err_at(start, format!("unsupported LaTeX color `{color_name}`")))?;
        self.skip_ws();
        if self.rest().starts_with('{') {
            self.pos = saved_pos;
            self.nodes = saved_nodes;
            return Ok(None);
        }
        self.bump_node(start)?;
        Ok(Some(fmt.with_color(rgb)))
    }

    pub(super) fn unexpected_eof_err(&self, stop: StopKind<'_>) -> LatexError {
        let msg = match stop {
            StopKind::CloseBrace => "unclosed `{` group".to_owned(),
            StopKind::RightDelim => "unclosed `\\left` without matching `\\right`".to_owned(),
            StopKind::CellDelim(env) => {
                format!("unclosed `\\begin{{{env}}}` without matching `\\end{{{env}}}`")
            }
            StopKind::Eof => "unexpected end of input".to_owned(),
        };
        err_at(self.pos, msg)
    }

    pub(super) fn try_attach_prescript(
        &mut self,
        items: &mut Vec<MathNode>,
        node: MathNode,
        depth: usize,
        fmt: RunFormat,
    ) -> Result<Option<MathNode>, LatexError> {
        let MathNode::Script { base, sub, sup } = &node else {
            return Ok(Some(node));
        };
        if !matches!(base.as_slice(), [MathNode::EmptyGroup]) {
            return Ok(Some(node));
        }
        self.skip_ws();
        if self.rest().is_empty()
            || self
                .rest()
                .starts_with(['}', '&', '+', '-', '=', '<', '>', ',', ';'])
            || self.rest().starts_with(r"\\")
            || matches!(self.peek_command_name(), Some("right" | "middle" | "end"))
        {
            return Ok(Some(node));
        }
        let target_atom = self.parse_atom(depth, fmt)?;
        self.bump_node(self.pos)?;
        let prescript = MathNode::PreScript {
            sub: sub.clone(),
            sup: sup.clone(),
            base: vec![target_atom],
        };
        let post = self.attach_post_scripts(prescript, depth, fmt)?;
        let _ = items;
        Ok(Some(post))
    }

    pub(super) fn parse_scripted_atom(
        &mut self,
        depth: usize,
        fmt: RunFormat,
    ) -> Result<MathNode, LatexError> {
        let atom = self.parse_atom(depth, fmt)?;
        self.attach_post_scripts(atom, depth, fmt)
    }

    pub(super) fn attach_post_scripts(
        &mut self,
        atom: MathNode,
        depth: usize,
        fmt: RunFormat,
    ) -> Result<MathNode, LatexError> {
        let mut sub: Option<Vec<MathNode>> = None;
        let mut sup: Option<Vec<MathNode>> = None;
        loop {
            self.skip_ws();
            if self.rest().starts_with('_') {
                if sub.is_some() {
                    return Err(err_at(self.pos, "double subscript"));
                }
                self.pos += 1;
                sub = Some(self.parse_arg_nodes(depth + 1, fmt)?);
            } else if self.rest().starts_with('^') {
                if sup.is_some() {
                    return Err(err_at(self.pos, "double superscript"));
                }
                self.pos += 1;
                sup = Some(self.parse_arg_nodes(depth + 1, fmt)?);
            } else {
                break;
            }
        }
        if sub.is_none() && sup.is_none() {
            return Ok(atom);
        }
        self.bump_node(self.pos)?;
        match atom {
            MathNode::GroupChr {
                top: true,
                chr,
                body,
                lim: None,
            } if sub.is_none() => Ok(MathNode::GroupChr {
                top: true,
                chr,
                body,
                lim: sup,
            }),
            MathNode::GroupChr {
                top: false,
                chr,
                body,
                lim: None,
            } if sup.is_none() => Ok(MathNode::GroupChr {
                top: false,
                chr,
                body,
                lim: sub,
            }),
            MathNode::Func { name, color }
                if LIMIT_FUNCTIONS.contains(&name.as_str())
                    && sup.is_none()
                    && let Some(lim) = sub =>
            {
                Ok(MathNode::Lim {
                    upper: false,
                    base: vec![MathNode::Func { name, color }],
                    lim,
                })
            }
            other => Ok(MathNode::Script {
                base: vec![other],
                sub,
                sup,
            }),
        }
    }

    pub(super) fn parse_arg_nodes(
        &mut self,
        depth: usize,
        fmt: RunFormat,
    ) -> Result<Vec<MathNode>, LatexError> {
        Self::check_depth(depth, self.pos)?;
        self.skip_ws();
        if self.rest().starts_with('{') {
            self.pos += 1;
            let inner = self.parse_sequence(depth, fmt, StopKind::CloseBrace)?;
            if !self.rest().starts_with('}') {
                return Err(err_at(self.pos, "expected closing `}`"));
            }
            self.pos += 1;
            Ok(inner)
        } else {
            let single = self.parse_atom(depth, fmt)?;
            Ok(vec![single])
        }
    }

    pub(super) fn parse_atom(
        &mut self,
        depth: usize,
        fmt: RunFormat,
    ) -> Result<MathNode, LatexError> {
        Self::check_depth(depth, self.pos)?;
        self.skip_ws();
        let start = self.pos;
        let ch = self
            .peek_char()
            .ok_or_else(|| err_at(start, "unexpected end of LaTeX expression"))?;
        match ch {
            '{' => {
                self.pos += 1;
                self.bump_node(start)?;
                let inner = self.parse_sequence(depth + 1, fmt, StopKind::CloseBrace)?;
                if !self.rest().starts_with('}') {
                    return Err(err_at(self.pos, "expected closing `}`"));
                }
                self.pos += 1;
                if inner.is_empty() {
                    Ok(MathNode::EmptyGroup)
                } else {
                    Ok(MathNode::Group(inner))
                }
            }
            '}' | '&' | '^' | '_' | '$' => Err(err_at(
                start,
                format!("unexpected token `{ch}` in LaTeX expression"),
            )),
            '\\' => self.parse_command(depth, fmt),
            _ => {
                self.next_char();
                self.bump_node(start)?;
                Ok(MathNode::Run {
                    text: ch.to_string(),
                    fmt,
                })
            }
        }
    }

    pub(super) fn parse_command(
        &mut self,
        depth: usize,
        fmt: RunFormat,
    ) -> Result<MathNode, LatexError> {
        let (cmd, start) = self
            .read_command_name()
            .ok_or_else(|| err_at(self.pos, "invalid backslash command"))?;
        self.bump_node(start)?;

        if let Some(node) = self.try_parse_escaped_or_space_cmd(cmd, fmt) {
            return Ok(node);
        }
        if let Some(sym) = lookup_symbol_unicode(cmd) {
            return Ok(MathNode::Run {
                text: sym.to_owned(),
                fmt,
            });
        }
        if MATH_FUNCTIONS.contains(&cmd) {
            return Ok(MathNode::Func {
                name: cmd.to_owned(),
                color: fmt.color,
            });
        }
        if let Some((_, chr, und_ovr)) = NARY_OPS.iter().find(|&&(n, _, _)| n == cmd) {
            return self.parse_nary(depth, fmt, chr, *und_ovr);
        }
        if let Some((_, acc_chr)) = ACCENTS.iter().find(|&&(n, _)| n == cmd) {
            let body = self.parse_arg_nodes(depth + 1, fmt)?;
            return Ok(MathNode::Accent { chr: acc_chr, body });
        }
        self.parse_structured_command(cmd, start, depth, fmt)
    }

    pub(super) fn try_parse_escaped_or_space_cmd(
        &self,
        cmd: &str,
        fmt: RunFormat,
    ) -> Option<MathNode> {
        let txt = match cmd {
            "{" => "{",
            "}" => "}",
            "%" => "%",
            "$" => "$",
            "&" => "&",
            "#" => "#",
            "_" => "_",
            "|" => "‖",
            " " => "\u{00A0}",
            "," => "\u{2009}",
            ":" => "\u{205F}",
            ";" => "\u{2005}",
            "!" => "",
            _ => return None,
        };
        Some(MathNode::Run {
            text: txt.to_owned(),
            fmt,
        })
    }

    pub(super) fn parse_structured_command(
        &mut self,
        cmd: &str,
        start: usize,
        depth: usize,
        fmt: RunFormat,
    ) -> Result<MathNode, LatexError> {
        match cmd {
            "frac" | "dfrac" | "tfrac" | "cfrac" => {
                let num = self.parse_arg_nodes(depth + 1, fmt)?;
                let den = self.parse_arg_nodes(depth + 1, fmt)?;
                Ok(MathNode::Fraction {
                    num,
                    den,
                    no_bar: false,
                })
            }
            "binom" | "dbinom" | "tbinom" => {
                let num = self.parse_arg_nodes(depth + 1, fmt)?;
                let den = self.parse_arg_nodes(depth + 1, fmt)?;
                Ok(MathNode::Delim {
                    beg: "(",
                    end: ")",
                    sep: "|",
                    segments: vec![vec![MathNode::Fraction {
                        num,
                        den,
                        no_bar: true,
                    }]],
                })
            }
            "sqrt" => self.parse_radical(depth, fmt),
            "left" => self.parse_delimited(depth, fmt),
            "begin" => self.parse_environment(depth, fmt),
            "overline" => Ok(MathNode::Bar {
                bottom: false,
                body: self.parse_arg_nodes(depth + 1, fmt)?,
            }),
            "underline" => Ok(MathNode::Bar {
                bottom: true,
                body: self.parse_arg_nodes(depth + 1, fmt)?,
            }),
            "widehat" => Ok(MathNode::Accent {
                chr: "\u{0302}",
                body: self.parse_arg_nodes(depth + 1, fmt)?,
            }),
            "widetilde" => Ok(MathNode::Accent {
                chr: "\u{0303}",
                body: self.parse_arg_nodes(depth + 1, fmt)?,
            }),
            "overbrace" => Ok(MathNode::GroupChr {
                top: true,
                chr: "\u{23DE}",
                body: self.parse_arg_nodes(depth + 1, fmt)?,
                lim: None,
            }),
            "underbrace" => Ok(MathNode::GroupChr {
                top: false,
                chr: "\u{23DF}",
                body: self.parse_arg_nodes(depth + 1, fmt)?,
                lim: None,
            }),
            "overset" => {
                let lim = self.parse_arg_nodes(depth + 1, fmt)?;
                let base = self.parse_arg_nodes(depth + 1, fmt)?;
                Ok(MathNode::Lim {
                    upper: true,
                    base,
                    lim,
                })
            }
            "underset" => {
                let lim = self.parse_arg_nodes(depth + 1, fmt)?;
                let base = self.parse_arg_nodes(depth + 1, fmt)?;
                Ok(MathNode::Lim {
                    upper: false,
                    base,
                    lim,
                })
            }
            "boxed" => Ok(MathNode::BorderBox {
                kind: BorderBoxKind::Boxed,
                body: self.parse_arg_nodes(depth + 1, fmt)?,
            }),
            "cancel" => Ok(MathNode::BorderBox {
                kind: BorderBoxKind::Cancel,
                body: self.parse_arg_nodes(depth + 1, fmt)?,
            }),
            "bcancel" => Ok(MathNode::BorderBox {
                kind: BorderBoxKind::Bcancel,
                body: self.parse_arg_nodes(depth + 1, fmt)?,
            }),
            "xcancel" => Ok(MathNode::BorderBox {
                kind: BorderBoxKind::Xcancel,
                body: self.parse_arg_nodes(depth + 1, fmt)?,
            }),
            "sout" => Ok(MathNode::BorderBox {
                kind: BorderBoxKind::Sout,
                body: self.parse_arg_nodes(depth + 1, fmt)?,
            }),
            "phantom" => Ok(MathNode::Phantom {
                kind: PhantomKind::Phantom,
                body: self.parse_arg_nodes(depth + 1, fmt)?,
            }),
            "hphantom" => Ok(MathNode::Phantom {
                kind: PhantomKind::HPhantom,
                body: self.parse_arg_nodes(depth + 1, fmt)?,
            }),
            "vphantom" => Ok(MathNode::Phantom {
                kind: PhantomKind::VPhantom,
                body: self.parse_arg_nodes(depth + 1, fmt)?,
            }),
            "smash" => Ok(MathNode::Phantom {
                kind: PhantomKind::Smash,
                body: self.parse_arg_nodes(depth + 1, fmt)?,
            }),
            "color" | "textcolor" => {
                let color_name = self.read_braced_ident("color")?;
                let rgb = parse_latex_color(&color_name).ok_or_else(|| {
                    err_at(start, format!("unsupported LaTeX color `{color_name}`"))
                })?;
                Ok(MathNode::Group(
                    self.parse_arg_nodes(depth + 1, fmt.with_color(rgb))?,
                ))
            }
            "text" | "textrm" | "mbox" => self.parse_text_arg(depth + 1, fmt.color),
            "mathrm" | "operatorname" => Ok(MathNode::Group(
                self.parse_arg_nodes(depth + 1, fmt.with_style(MathRunStyle::Plain))?,
            )),
            "mathbf" | "boldsymbol" => Ok(MathNode::Group(
                self.parse_arg_nodes(depth + 1, fmt.with_bold())?,
            )),
            "mathit" => Ok(MathNode::Group(
                self.parse_arg_nodes(depth + 1, fmt.with_italic())?,
            )),
            "mathbb" => Ok(MathNode::Group(self.parse_arg_nodes(
                depth + 1,
                fmt.with_style(MathRunStyle::DoubleStruck),
            )?)),
            "mathcal" => Ok(MathNode::Group(
                self.parse_arg_nodes(depth + 1, fmt.with_style(MathRunStyle::Script))?,
            )),
            "mathsf" => Ok(MathNode::Group(
                self.parse_arg_nodes(depth + 1, fmt.with_style(MathRunStyle::SansSerif))?,
            )),
            "mathtt" => Ok(MathNode::Group(
                self.parse_arg_nodes(depth + 1, fmt.with_style(MathRunStyle::Monospace))?,
            )),
            "mathfrak" => Ok(MathNode::Group(
                self.parse_arg_nodes(depth + 1, fmt.with_style(MathRunStyle::Fraktur))?,
            )),
            "right" | "middle" | "end" | "\\" => {
                Err(err_at(start, format!("unexpected `\\{cmd}` outside block")))
            }
            _ => Err(err_at(
                start,
                format!("unsupported LaTeX command `\\{cmd}`"),
            )),
        }
    }

    pub(super) fn parse_text_arg(
        &mut self,
        depth: usize,
        color: Option<[u8; 3]>,
    ) -> Result<MathNode, LatexError> {
        Self::check_depth(depth, self.pos)?;
        self.skip_ws();
        let start = self.pos;
        if !self.rest().starts_with('{') {
            let ch = self
                .next_char()
                .ok_or_else(|| err_at(start, "expected `{...}` argument for `\\text`"))?;
            return Ok(MathNode::Run {
                text: ch.to_string(),
                fmt: RunFormat {
                    style: MathRunStyle::Text,
                    color,
                },
            });
        }
        self.pos += 1;
        let mut brace_depth = 1usize;
        let mut buf = String::new();
        while let Some(ch) = self.next_char() {
            if ch == '\\' {
                if let Some(esc) = self.next_char() {
                    buf.push(esc);
                } else {
                    return Err(err_at(self.pos, "dangling backslash inside `\\text`"));
                }
            } else if ch == '{' {
                brace_depth += 1;
                Self::check_depth(depth + brace_depth, self.pos)?;
                buf.push('{');
            } else if ch == '}' {
                brace_depth -= 1;
                if brace_depth == 0 {
                    return Ok(MathNode::Run {
                        text: buf,
                        fmt: RunFormat {
                            style: MathRunStyle::Text,
                            color,
                        },
                    });
                }
                buf.push('}');
            } else {
                buf.push(ch);
            }
        }
        Err(err_at(start, "unclosed `{` in `\\text`"))
    }

    pub(super) fn parse_radical(
        &mut self,
        depth: usize,
        fmt: RunFormat,
    ) -> Result<MathNode, LatexError> {
        Self::check_depth(depth + 1, self.pos)?;
        self.skip_ws();
        let deg = if self.rest().starts_with('[') {
            let deg_start = self.pos;
            self.pos += 1;
            let raw_deg = self.scan_bracket_inner(deg_start)?;
            if raw_deg.trim().is_empty() {
                None
            } else {
                let mut sub = Parser::new(raw_deg);
                sub.nodes = self.nodes;
                let parsed = sub.parse_sequence(depth + 1, fmt, StopKind::Eof)?;
                self.nodes = sub.nodes;
                Some(parsed)
            }
        } else {
            None
        };
        let body = self.parse_arg_nodes(depth + 1, fmt)?;
        Ok(MathNode::Radical { deg, body })
    }

    pub(super) fn scan_bracket_inner(&mut self, start: usize) -> Result<&'a str, LatexError> {
        let inner_start = self.pos;
        let mut brace_depth = 0usize;
        let mut bracket_depth = 1usize;
        while let Some(ch) = self.next_char() {
            match ch {
                '\\' => {
                    let _ = self.next_char();
                }
                '{' => brace_depth += 1,
                '}' => brace_depth = brace_depth.saturating_sub(1),
                '[' if brace_depth == 0 => bracket_depth += 1,
                ']' if brace_depth == 0 => {
                    bracket_depth -= 1;
                    if bracket_depth == 0 {
                        return Ok(&self.src[inner_start..(self.pos - 1)]);
                    }
                }
                _ => {}
            }
        }
        Err(err_at(start, "unclosed `[` in `\\sqrt`"))
    }

    pub(super) fn parse_nary(
        &mut self,
        depth: usize,
        fmt: RunFormat,
        chr: &'static str,
        default_und_ovr: bool,
    ) -> Result<MathNode, LatexError> {
        let mut und_ovr = default_und_ovr;
        self.skip_ws();
        if let Some(name) = self.peek_command_name() {
            if name == "limits" {
                let _ = self.read_command_name();
                und_ovr = true;
            } else if name == "nolimits" {
                let _ = self.read_command_name();
                und_ovr = false;
            }
        }
        let mut sub: Option<Vec<MathNode>> = None;
        let mut sup: Option<Vec<MathNode>> = None;
        loop {
            self.skip_ws();
            if self.rest().starts_with('_') {
                if sub.is_some() {
                    return Err(err_at(self.pos, "double subscript on n-ary operator"));
                }
                self.pos += 1;
                sub = Some(self.parse_arg_nodes(depth + 1, fmt)?);
            } else if self.rest().starts_with('^') {
                if sup.is_some() {
                    return Err(err_at(self.pos, "double superscript on n-ary operator"));
                }
                self.pos += 1;
                sup = Some(self.parse_arg_nodes(depth + 1, fmt)?);
            } else {
                break;
            }
        }
        let body = self.parse_nary_body(depth + 1, fmt)?;
        Ok(MathNode::Nary {
            chr,
            und_ovr,
            sub,
            sup,
            body,
        })
    }

    pub(super) fn parse_nary_body(
        &mut self,
        depth: usize,
        fmt: RunFormat,
    ) -> Result<Vec<MathNode>, LatexError> {
        Self::check_depth(depth, self.pos)?;
        let mut body = Vec::new();
        let mut paren_depth = 0usize;
        loop {
            self.skip_ws();
            if self.rest().is_empty()
                || self.rest().starts_with(['}', '&'])
                || self.rest().starts_with(r"\\")
                || matches!(self.peek_command_name(), Some("right" | "middle" | "end"))
            {
                break;
            }
            if paren_depth == 0 && self.at_nary_stop_token() {
                break;
            }
            if self.rest().starts_with('(') {
                paren_depth += 1;
            } else if self.rest().starts_with(')') {
                if paren_depth == 0 {
                    break;
                }
                paren_depth -= 1;
            }
            let item = self.parse_scripted_atom(depth, fmt)?;
            if let Some(handled) = self.try_attach_prescript(&mut body, item, depth, fmt)? {
                body.push(handled);
            }
        }
        Ok(body)
    }

    pub(super) fn at_nary_stop_token(&self) -> bool {
        if let Some(ch) = self.peek_char()
            && matches!(ch, '+' | '-' | '=' | '<' | '>' | ',' | ';')
        {
            return true;
        }
        let Some(cmd) = self.peek_command_name() else {
            return false;
        };
        matches!(
            cmd,
            "pm" | "mp"
                | "leq"
                | "le"
                | "geq"
                | "ge"
                | "neq"
                | "ne"
                | "approx"
                | "equiv"
                | "sim"
                | "simeq"
                | "cong"
                | "propto"
                | "subset"
                | "supset"
                | "subseteq"
                | "supseteq"
                | "in"
                | "notin"
                | "to"
                | "rightarrow"
                | "gets"
                | "leftarrow"
                | "mapsto"
                | "Rightarrow"
                | "implies"
                | "Leftrightarrow"
                | "iff"
        )
    }

    pub(super) fn parse_delim_token(&mut self) -> Result<&'static str, LatexError> {
        self.skip_ws();
        let start = self.pos;
        if self.rest().starts_with('\\') {
            let (cmd, _) = self
                .read_command_name()
                .ok_or_else(|| err_at(start, "expected delimiter after `\\left`/`\\right`"))?;
            return ESCAPED_DELIMITERS
                .iter()
                .find(|&&(k, _)| k == cmd)
                .map(|&(_, v)| v)
                .ok_or_else(|| err_at(start, format!("unsupported delimiter `\\{cmd}`")));
        }
        let ch = self
            .next_char()
            .ok_or_else(|| err_at(start, "expected delimiter token"))?;
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        UNESCAPED_DELIMITERS
            .iter()
            .find(|&&(k, _)| k == s)
            .map(|&(_, v)| v)
            .ok_or_else(|| err_at(start, format!("unsupported delimiter `{s}`")))
    }

    pub(super) fn parse_delimited(
        &mut self,
        depth: usize,
        fmt: RunFormat,
    ) -> Result<MathNode, LatexError> {
        Self::check_depth(depth + 1, self.pos)?;
        let beg = self.parse_delim_token()?;
        let mut segments = Vec::new();
        let mut sep = "|";
        loop {
            let seg = self.parse_sequence(depth + 1, fmt, StopKind::RightDelim)?;
            segments.push(seg);
            let Some((cmd, start)) = self.read_command_name() else {
                return Err(err_at(
                    self.pos,
                    "unclosed `\\left` without matching `\\right`",
                ));
            };
            if cmd == "middle" {
                sep = self.parse_delim_token()?;
                continue;
            }
            if cmd == "right" {
                let end = self.parse_delim_token()?;
                return Ok(MathNode::Delim {
                    beg,
                    end,
                    sep,
                    segments,
                });
            }
            return Err(err_at(start, "expected `\\right` delimiter"));
        }
    }

    pub(super) fn read_braced_ident(&mut self, context: &str) -> Result<String, LatexError> {
        self.skip_ws();
        let start = self.pos;
        if !self.rest().starts_with('{') {
            return Err(err_at(
                start,
                format!("expected `{context}` name in braces"),
            ));
        }
        self.pos += 1;
        let name_start = self.pos;
        while let Some(ch) = self.peek_char() {
            if ch == '}' {
                let name = self.src[name_start..self.pos].trim().to_owned();
                self.pos += 1;
                return Ok(name);
            }
            if ch == '{' || ch == '\\' {
                return Err(err_at(self.pos, format!("invalid `{context}` name")));
            }
            self.pos += ch.len_utf8();
        }
        Err(err_at(start, format!("unclosed `{context}` brace")))
    }

    pub(super) fn parse_environment(
        &mut self,
        depth: usize,
        fmt: RunFormat,
    ) -> Result<MathNode, LatexError> {
        Self::check_depth(depth + 1, self.pos)?;
        let start = self.pos;
        let env = self.read_braced_ident("environment")?;
        if !ENVIRONMENTS.contains(&env.as_str()) {
            return Err(err_at(
                start,
                format!("unsupported LaTeX environment `\\begin{{{env}}}`"),
            ));
        }

        let mut rows: Vec<Vec<Vec<MathNode>>> = Vec::new();
        let mut current_row: Vec<Vec<MathNode>> = Vec::new();
        loop {
            let cell = self.parse_sequence(depth + 1, fmt, StopKind::CellDelim(env.as_str()))?;
            current_row.push(cell);
            self.skip_ws();
            if self.rest().starts_with('&') {
                self.pos += 1;
                continue;
            }
            if self.rest().starts_with(r"\\") {
                self.pos += 2;
                rows.push(std::mem::take(&mut current_row));
                self.skip_ws();
                if matches!(self.peek_command_name(), Some("end")) {
                    break;
                }
                continue;
            }
            if matches!(self.peek_command_name(), Some("end")) {
                rows.push(current_row);
                break;
            }
            return Err(err_at(
                self.pos,
                format!("unclosed `\\begin{{{env}}}` environment"),
            ));
        }

        let (end_cmd, end_start) = self
            .read_command_name()
            .ok_or_else(|| err_at(self.pos, format!("expected `\\end{{{env}}}`")))?;
        if end_cmd != "end" {
            return Err(err_at(end_start, format!("expected `\\end{{{env}}}`")));
        }
        let end_env = self.read_braced_ident("environment")?;
        if end_env != env {
            return Err(err_at(
                end_start,
                format!("mismatched `\\end{{{end_env}}}` for `\\begin{{{env}}}`"),
            ));
        }
        self.bump_node(start)?;

        if matches!(
            env.as_str(),
            "aligned" | "align" | "align*" | "eqnarray" | "eqnarray*"
        ) {
            let eq_rows = rows
                .into_iter()
                .map(|cells| {
                    let mut merged = Vec::new();
                    for (idx, cell) in cells.into_iter().enumerate() {
                        if idx > 0 {
                            merged.push(MathNode::AlignMark);
                        }
                        merged.extend(cell);
                    }
                    merged
                })
                .collect();
            return Ok(MathNode::EqArr { rows: eq_rows });
        }

        let max_cols = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        for row in &mut rows {
            while row.len() < max_cols {
                row.push(Vec::new());
            }
        }
        let left_align = env == "cases";
        let matrix = MathNode::Matrix { rows, left_align };
        Ok(wrap_matrix_delimiter(&env, matrix))
    }
}
