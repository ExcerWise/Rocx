//! Bounded legacy Word `EQ` field parser and OMML `<m:oMath>` lowerer.
//!
//! Supports `\f(num,den)`, `\r(rad)`/`\r(n,rad)`, `\s\up|\do(text)`, `\o(...)`,
//! `\b(...)`, `\i(...)`, `\a(...)`, `\d(...)`, and `\l(...)`, bounded by
//! `MAX_FIELD_EXPANSION_DEPTH` (16) and `MAX_EQ_NODES`.

use std::sync::Arc;

use rocx_contracts::NodeId;
use rocx_store::{
    NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlText, PrefixTag,
    XmlNamespace,
};

use crate::limits::MAX_FIELD_EXPANSION_DEPTH;

const MAX_EQ_NODES: usize = 256;

/// Parsed AST node inside a legacy `EQ` field expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EqNode {
    /// Literal run text inside an `EQ` expression.
    Text(String),
    /// Vertical fraction (`\f(num, den)`).
    Fraction {
        /// Numerator subtree.
        num: Vec<EqNode>,
        /// Denominator subtree.
        den: Vec<EqNode>,
    },
    /// Radical (`\r(rad)` or `\r(deg, rad)`).
    Radical {
        /// Optional root degree (`None` for square root).
        deg: Option<Vec<EqNode>>,
        /// Radicand subtree.
        rad: Vec<EqNode>,
    },
    /// Superscript/subscript positioning (`\s\up|\do|\ai|\di`).
    Script {
        /// Base expression (empty for standalone vertical offset).
        base: Vec<EqNode>,
        /// Optional subscript expression.
        sub: Option<Vec<EqNode>>,
        /// Optional superscript expression.
        sup: Option<Vec<EqNode>>,
    },
    /// Delimiter brackets (`\b\lc\rc\bc(...)`).
    Bracket {
        /// Left delimiter character/string.
        left: String,
        /// Right delimiter character/string.
        right: String,
        /// Enclosed expression.
        body: Vec<EqNode>,
    },
    /// Integral, sum, or product operator (`\i`).
    Integral {
        /// Operator glyph (`∫`, `∑`, `∏`, or custom `\fc`).
        chr: String,
        /// Whether limits sit inline (`\in`) vs stacked (`undOvr`).
        inline_limits: bool,
        /// Lower limit expression.
        lower: Vec<EqNode>,
        /// Upper limit expression.
        upper: Vec<EqNode>,
        /// Integrand / summand body expression.
        body: Vec<EqNode>,
    },
    /// Matrix / grid array (`\a\coN(...)`).
    Array {
        /// Column count (`\co`).
        cols: usize,
        /// Row-major cell expressions.
        items: Vec<Vec<EqNode>>,
    },
    /// Overstrike / stacked accent (`\o(...)`).
    Overstrike {
        /// Stacked items from bottom to top.
        items: Vec<Vec<EqNode>>,
    },
    /// Horizontal spacing displacement (`\d`).
    Displace {
        /// Equivalent space count.
        spaces: usize,
    },
    /// Comma-separated list (`\l(...)`).
    List {
        /// Element expressions in order.
        items: Vec<Vec<EqNode>>,
    },
}

struct EqParser<'a> {
    chars: &'a [char],
    pos: usize,
    node_count: usize,
}

impl<'a> EqParser<'a> {
    fn new(chars: &'a [char]) -> Self {
        Self {
            chars,
            pos: 0,
            node_count: 0,
        }
    }

    fn bump_node(&mut self) -> bool {
        if self.node_count >= MAX_EQ_NODES {
            return false;
        }
        self.node_count += 1;
        true
    }

    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn parse_seq(&mut self, depth: usize, stop_on_comma_or_paren: bool) -> Option<Vec<EqNode>> {
        if depth >= MAX_FIELD_EXPANSION_DEPTH {
            return None;
        }
        let mut nodes = Vec::new();
        while let Some(ch) = self.peek() {
            if stop_on_comma_or_paren && matches!(ch, ',' | ')') {
                break;
            }
            if ch == '\\' {
                if !self.bump_node() {
                    return None;
                }
                self.parse_switch_into(depth, &mut nodes)?;
            } else {
                let text = self.scan_plain_text(stop_on_comma_or_paren);
                if !text.is_empty() && self.bump_node() {
                    nodes.push(EqNode::Text(text));
                }
            }
        }
        Some(nodes)
    }

    fn scan_plain_text(&mut self, stop_on_comma_or_paren: bool) -> String {
        let mut out = String::new();
        while let Some(ch) = self.peek() {
            if ch == '\\' || (stop_on_comma_or_paren && matches!(ch, ',' | ')')) {
                break;
            }
            out.push(ch);
            self.pos += 1;
        }
        out
    }

    fn parse_switch_into(&mut self, depth: usize, out: &mut Vec<EqNode>) -> Option<()> {
        self.pos += 1; // consume '\'
        let Some(cmd) = self.peek() else {
            return Some(());
        };
        let lower = cmd.to_ascii_lowercase();
        self.pos += 1;
        match lower {
            'f' => {
                let mut args = self.parse_paren_args(depth + 1)?;
                let den = args.pop().unwrap_or_default();
                let num = args.pop().unwrap_or_default();
                out.push(EqNode::Fraction { num, den });
            }
            'r' => {
                let mut args = self.parse_paren_args(depth + 1)?;
                let (deg, rad) = if args.len() >= 2 {
                    let r = args.pop().unwrap_or_default();
                    let d = args.pop().unwrap_or_default();
                    (Some(d), r)
                } else {
                    (None, args.pop().unwrap_or_default())
                };
                out.push(EqNode::Radical { deg, rad });
            }
            's' => self.parse_script_switch(depth, out)?,
            'b' => self.parse_bracket_switch(depth, out)?,
            'i' => self.parse_integral_switch(depth, out)?,
            'a' => self.parse_array_switch(depth, out)?,
            'o' => {
                self.skip_eq_sub_options();
                let items = self.parse_paren_args(depth + 1)?;
                out.push(EqNode::Overstrike { items });
            }
            'd' => self.parse_displace_switch(depth, out),
            'l' => {
                let items = self.parse_paren_args(depth + 1)?;
                out.push(EqNode::List { items });
            }
            _ => {
                // Escaped literal character or unknown switch flag
                out.push(EqNode::Text(cmd.to_string()));
            }
        }
        Some(())
    }

    fn parse_paren_args(&mut self, depth: usize) -> Option<Vec<Vec<EqNode>>> {
        self.skip_ws();
        if self.peek() != Some('(') {
            return Some(Vec::new());
        }
        self.pos += 1;
        let mut args = Vec::new();
        loop {
            let arg = self.parse_seq(depth, true)?;
            args.push(arg);
            match self.peek() {
                Some(',') => {
                    self.pos += 1;
                    if args.len() >= 64 {
                        break;
                    }
                }
                Some(')') => {
                    self.pos += 1;
                    break;
                }
                _ => break,
            }
        }
        Some(args)
    }

    fn read_sub_word(&mut self) -> Option<String> {
        self.skip_ws();
        if self.peek() != Some('\\') {
            return None;
        }
        let saved = self.pos;
        self.pos += 1;
        let mut word = String::new();
        while let Some(c) = self.peek() {
            if c.is_ascii_alphabetic() && word.len() < 4 {
                word.push(c.to_ascii_lowercase());
                self.pos += 1;
            } else {
                break;
            }
        }
        if word.is_empty() {
            self.pos = saved;
            None
        } else {
            Some(word)
        }
    }

    fn skip_digits(&mut self) -> Option<usize> {
        let mut n = 0usize;
        let mut any = false;
        while let Some(c) = self.peek() {
            if let Some(d) = c.to_digit(10) {
                n = n.saturating_mul(10).saturating_add(d as usize);
                any = true;
                self.pos += 1;
            } else {
                break;
            }
        }
        any.then_some(n)
    }

    fn skip_eq_sub_options(&mut self) {
        for _ in 0..8 {
            self.skip_ws();
            if self.peek() != Some('\\') {
                break;
            }
            let saved = self.pos;
            let Some(w) = self.read_sub_word() else {
                self.pos = saved;
                break;
            };
            let _ = self.skip_digits();
            if matches!(w.as_str(), "al" | "ac" | "ar" | "vs" | "hs" | "co") {
                continue;
            }
            self.pos = saved;
            break;
        }
    }

    fn parse_script_switch(&mut self, depth: usize, out: &mut Vec<EqNode>) -> Option<()> {
        enum Mode {
            Up,
            Down,
            Both,
        }
        let mut mode = Mode::Both;
        self.skip_ws();
        if let Some(sub) = self.read_sub_word() {
            let _ = self.skip_digits();
            mode = match sub.as_str() {
                "up" => Mode::Up,
                "do" => Mode::Down,
                _ => Mode::Both,
            };
        }
        let mut args = self.parse_paren_args(depth + 1)?;
        let base = take_preceding_base(out);
        let (sub, sup) = match mode {
            Mode::Up => (None, Some(args.pop().unwrap_or_default())),
            Mode::Down => (Some(args.pop().unwrap_or_default()), None),
            Mode::Both => {
                let dn = (args.len() >= 2).then(|| args.pop().unwrap_or_default());
                let up = (!args.is_empty()).then(|| args.pop().unwrap_or_default());
                (dn, up)
            }
        };
        out.push(EqNode::Script { base, sub, sup });
        Some(())
    }

    fn parse_bracket_switch(&mut self, depth: usize, out: &mut Vec<EqNode>) -> Option<()> {
        let mut left = "(".to_owned();
        let mut right = ")".to_owned();
        for _ in 0..4 {
            self.skip_ws();
            if self.peek() != Some('\\') {
                break;
            }
            let saved = self.pos;
            let Some(opt) = self.read_sub_word() else {
                self.pos = saved;
                break;
            };
            if matches!(opt.as_str(), "lc" | "rc" | "bc") {
                if self.peek() == Some('\\') {
                    self.pos += 1;
                }
                if let Some(ch) = self.peek() {
                    self.pos += 1;
                    let s = ch.to_string();
                    match opt.as_str() {
                        "lc" => left = s,
                        "rc" => right = s,
                        "bc" => {
                            left = s;
                            right = matching_closing_bracket(ch);
                        }
                        _ => {}
                    }
                }
            } else {
                self.pos = saved;
                break;
            }
        }
        let mut args = self.parse_paren_args(depth + 1)?;
        let body = args.pop().unwrap_or_default();
        out.push(EqNode::Bracket { left, right, body });
        Some(())
    }

    fn parse_integral_switch(&mut self, depth: usize, out: &mut Vec<EqNode>) -> Option<()> {
        let mut chr = "∫".to_owned();
        let mut inline_limits = false;
        for _ in 0..4 {
            self.skip_ws();
            if self.peek() != Some('\\') {
                break;
            }
            let saved = self.pos;
            let Some(opt) = self.read_sub_word() else {
                self.pos = saved;
                break;
            };
            match opt.as_str() {
                "su" => chr = "∑".to_owned(),
                "pr" => chr = "∏".to_owned(),
                "in" => inline_limits = true,
                "fc" => {
                    if self.peek() == Some('\\') {
                        self.pos += 1;
                    }
                    if let Some(c) = self.peek() {
                        self.pos += 1;
                        chr = c.to_string();
                    }
                }
                _ => {
                    self.pos = saved;
                    break;
                }
            }
        }
        let mut args = self.parse_paren_args(depth + 1)?;
        let body = if args.len() >= 3 {
            args.pop().unwrap_or_default()
        } else {
            Vec::new()
        };
        let upper = if args.len() >= 2 {
            args.pop().unwrap_or_default()
        } else {
            Vec::new()
        };
        let lower = args.pop().unwrap_or_default();
        out.push(EqNode::Integral {
            chr,
            inline_limits,
            lower,
            upper,
            body,
        });
        Some(())
    }

    fn parse_array_switch(&mut self, depth: usize, out: &mut Vec<EqNode>) -> Option<()> {
        let mut cols = 1usize;
        for _ in 0..6 {
            self.skip_ws();
            if self.peek() != Some('\\') {
                break;
            }
            let saved = self.pos;
            let Some(opt) = self.read_sub_word() else {
                self.pos = saved;
                break;
            };
            match opt.as_str() {
                "co" => {
                    cols = self.skip_digits().unwrap_or(1).clamp(1, 16);
                }
                "al" | "ac" | "ar" => {}
                "vs" | "hs" => {
                    let _ = self.skip_digits();
                }
                _ => {
                    self.pos = saved;
                    break;
                }
            }
        }
        let items = self.parse_paren_args(depth + 1)?;
        out.push(EqNode::Array { cols, items });
        Some(())
    }

    fn parse_displace_switch(&mut self, depth: usize, out: &mut Vec<EqNode>) {
        let mut pt = 0usize;
        for _ in 0..4 {
            self.skip_ws();
            if self.peek() != Some('\\') {
                break;
            }
            let saved = self.pos;
            let Some(opt) = self.read_sub_word() else {
                self.pos = saved;
                break;
            };
            match opt.as_str() {
                "fo" => pt = pt.saturating_add(self.skip_digits().unwrap_or(0)),
                "ba" | "li" => {
                    let _ = self.skip_digits();
                }
                _ => {
                    self.pos = saved;
                    break;
                }
            }
        }
        if self.peek() == Some('(') {
            let _ = self.parse_paren_args(depth + 1);
        }
        let spaces = (pt / 4).clamp(1, 16);
        out.push(EqNode::Displace { spaces });
    }
}

fn take_preceding_base(out: &mut Vec<EqNode>) -> Vec<EqNode> {
    let Some(last) = out.pop() else {
        return Vec::new();
    };
    if let EqNode::Text(mut s) = last {
        let trimmed_end = s.trim_end_matches(' ');
        if trimmed_end.is_empty() {
            return Vec::new();
        }
        if let Some((idx, ch)) = trimmed_end.char_indices().last()
            && idx > 0
        {
            let prefix = trimmed_end[..idx].to_owned();
            out.push(EqNode::Text(prefix));
            return vec![EqNode::Text(ch.to_string())];
        }
        s.truncate(trimmed_end.len());
        return vec![EqNode::Text(s)];
    }
    vec![last]
}

fn matching_closing_bracket(open: char) -> String {
    match open {
        '(' => ")".to_owned(),
        '[' => "]".to_owned(),
        '{' => "}".to_owned(),
        '<' => ">".to_owned(),
        _ => open.to_string(),
    }
}

/// Parses the argument portion of a legacy `EQ` field instruction into bounded AST nodes.
#[must_use]
pub fn parse_eq_field(expr: &str) -> Option<Vec<EqNode>> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return None;
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let mut parser = EqParser::new(&chars);
    let nodes = parser.parse_seq(0, false)?;
    (!nodes.is_empty()).then_some(nodes)
}

/// Formats parsed `EQ` nodes into a readable fallback string (used when `EQ` appears inside
/// a string-interpolating instruction like `QUOTE`).
#[must_use]
pub fn eq_nodes_to_plain_text(nodes: &[EqNode]) -> String {
    let mut out = String::new();
    append_eq_plain(nodes, &mut out, 0);
    out
}

fn append_eq_plain(nodes: &[EqNode], out: &mut String, depth: usize) {
    if depth >= MAX_FIELD_EXPANSION_DEPTH {
        return;
    }
    for node in nodes {
        match node {
            EqNode::Text(t) => out.push_str(t),
            EqNode::Fraction { num, den } => {
                out.push('(');
                append_eq_plain(num, out, depth + 1);
                out.push('/');
                append_eq_plain(den, out, depth + 1);
                out.push(')');
            }
            EqNode::Radical { deg, rad } => {
                if let Some(d) = deg {
                    append_eq_plain(d, out, depth + 1);
                }
                out.push('√');
                out.push('(');
                append_eq_plain(rad, out, depth + 1);
                out.push(')');
            }
            EqNode::Script { base, sub, sup } => {
                append_eq_plain(base, out, depth + 1);
                if let Some(sb) = sub {
                    out.push('_');
                    append_eq_plain(sb, out, depth + 1);
                }
                if let Some(sp) = sup {
                    out.push('^');
                    append_eq_plain(sp, out, depth + 1);
                }
            }
            EqNode::Bracket { left, right, body } => {
                out.push_str(left);
                append_eq_plain(body, out, depth + 1);
                out.push_str(right);
            }
            EqNode::Integral {
                chr,
                lower,
                upper,
                body,
                ..
            } => {
                out.push_str(chr);
                if !lower.is_empty() {
                    out.push('_');
                    append_eq_plain(lower, out, depth + 1);
                }
                if !upper.is_empty() {
                    out.push('^');
                    append_eq_plain(upper, out, depth + 1);
                }
                out.push(' ');
                append_eq_plain(body, out, depth + 1);
            }
            EqNode::Array { items, .. } | EqNode::List { items } => {
                for (idx, item) in items.iter().enumerate() {
                    if idx > 0 {
                        out.push_str(", ");
                    }
                    append_eq_plain(item, out, depth + 1);
                }
            }
            EqNode::Overstrike { items } => {
                for item in items {
                    append_eq_plain(item, out, depth + 1);
                }
            }
            EqNode::Displace { spaces } => {
                for _ in 0..*spaces {
                    out.push(' ');
                }
            }
        }
    }
}

/// Lowers parsed `EQ` AST nodes into an `<m:oMath>` element consumed natively by `omml.rs`.
#[must_use]
pub(crate) fn eq_nodes_to_omml_element(nodes: &[EqNode], seed_id: NodeId) -> Arc<OoxmlElement> {
    let mut alloc = NodeIdAllocator::starting_at(seed_id.0.saturating_add(1).max(1));
    let children = lower_eq_seq(nodes, &mut alloc, 0);
    omml_elem("oMath", Vec::new(), children, &mut alloc)
}

fn omml_elem(
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::M,
        namespace: XmlNamespace::Omml,
        local_name: Arc::from(local),
        meta: None,
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

fn omml_node(local: &str, children: Vec<OoxmlNode>, alloc: &mut NodeIdAllocator) -> OoxmlNode {
    OoxmlNode::Element(omml_elem(local, Vec::new(), children, alloc))
}

fn omml_val(local: &str, val: &str, alloc: &mut NodeIdAllocator) -> OoxmlNode {
    let attr = OoxmlAttribute::new(XmlNamespace::Omml, "val", Some("m".into()), val);
    OoxmlNode::Element(omml_elem(local, vec![attr], Vec::new(), alloc))
}

fn omml_run(text: &str, alloc: &mut NodeIdAllocator) -> OoxmlNode {
    let txt = OoxmlNode::Text(Arc::new(OoxmlText {
        id: alloc.alloc(),
        value: text.into(),
    }));
    let t = omml_node("t", vec![txt], alloc);
    omml_node("r", vec![t], alloc)
}

fn lower_eq_container(
    tag: &str,
    nodes: &[EqNode],
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> OoxmlNode {
    let children = lower_eq_seq(nodes, alloc, depth);
    omml_node(tag, children, alloc)
}

fn lower_eq_seq(nodes: &[EqNode], alloc: &mut NodeIdAllocator, depth: usize) -> Vec<OoxmlNode> {
    if depth >= MAX_FIELD_EXPANSION_DEPTH {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        out.push(lower_eq_node(node, alloc, depth));
    }
    out
}

fn lower_eq_node(node: &EqNode, alloc: &mut NodeIdAllocator, depth: usize) -> OoxmlNode {
    match node {
        EqNode::Text(t) => omml_run(t, alloc),
        EqNode::Fraction { num, den } => omml_node(
            "f",
            vec![
                lower_eq_container("num", num, alloc, depth + 1),
                lower_eq_container("den", den, alloc, depth + 1),
            ],
            alloc,
        ),
        EqNode::Radical { deg, rad } => {
            let mut ch = Vec::with_capacity(3);
            if let Some(d) = deg {
                ch.push(lower_eq_container("deg", d, alloc, depth + 1));
            } else {
                ch.push(omml_node(
                    "radPr",
                    vec![omml_val("degHide", "1", alloc)],
                    alloc,
                ));
                ch.push(omml_node("deg", Vec::new(), alloc));
            }
            ch.push(lower_eq_container("e", rad, alloc, depth + 1));
            omml_node("rad", ch, alloc)
        }
        EqNode::Script { base, sub, sup } => match (sub, sup) {
            (Some(sb), Some(sp)) => omml_node(
                "sSubSup",
                vec![
                    lower_eq_container("e", base, alloc, depth + 1),
                    lower_eq_container("sub", sb, alloc, depth + 1),
                    lower_eq_container("sup", sp, alloc, depth + 1),
                ],
                alloc,
            ),
            (Some(sb), None) => omml_node(
                "sSub",
                vec![
                    lower_eq_container("e", base, alloc, depth + 1),
                    lower_eq_container("sub", sb, alloc, depth + 1),
                ],
                alloc,
            ),
            (None, Some(sp)) => omml_node(
                "sSup",
                vec![
                    lower_eq_container("e", base, alloc, depth + 1),
                    lower_eq_container("sup", sp, alloc, depth + 1),
                ],
                alloc,
            ),
            (None, None) => lower_eq_container("e", base, alloc, depth + 1),
        },
        EqNode::Bracket { left, right, body } => omml_node(
            "d",
            vec![
                omml_node(
                    "dPr",
                    vec![
                        omml_val("begChr", left, alloc),
                        omml_val("endChr", right, alloc),
                    ],
                    alloc,
                ),
                lower_eq_container("e", body, alloc, depth + 1),
            ],
            alloc,
        ),
        EqNode::Integral {
            chr,
            inline_limits,
            lower,
            upper,
            body,
        } => {
            let mut pr = vec![
                omml_val("chr", chr, alloc),
                omml_val(
                    "limLoc",
                    if *inline_limits { "subSup" } else { "undOvr" },
                    alloc,
                ),
            ];
            if lower.is_empty() {
                pr.push(omml_val("subHide", "1", alloc));
            }
            if upper.is_empty() {
                pr.push(omml_val("supHide", "1", alloc));
            }
            omml_node(
                "nary",
                vec![
                    omml_node("naryPr", pr, alloc),
                    lower_eq_container("sub", lower, alloc, depth + 1),
                    lower_eq_container("sup", upper, alloc, depth + 1),
                    lower_eq_container("e", body, alloc, depth + 1),
                ],
                alloc,
            )
        }
        EqNode::Array { cols, items } => {
            let c = (*cols).max(1);
            let mut rows = Vec::new();
            for chunk in items.chunks(c) {
                let mut cells: Vec<OoxmlNode> = chunk
                    .iter()
                    .map(|it| lower_eq_container("e", it, alloc, depth + 1))
                    .collect();
                while cells.len() < c {
                    cells.push(omml_node("e", Vec::new(), alloc));
                }
                rows.push(omml_node("mr", cells, alloc));
            }
            omml_node("m", rows, alloc)
        }
        EqNode::Overstrike { items } => {
            if items.len() == 2 && items[1].len() == 1 && let EqNode::Text(ref mark) = items[1][0] {
                let trimmed = mark.trim();
                if matches!(trimmed, "¯" | "_" | "-") {
                    return omml_node(
                        "bar",
                        vec![lower_eq_container("e", &items[0], alloc, depth + 1)],
                        alloc,
                    );
                }
                if matches!(trimmed, "^" | "~" | "·" | "¨" | "´") {
                    return omml_node(
                        "acc",
                        vec![
                            omml_node("accPr", vec![omml_val("chr", trimmed, alloc)], alloc),
                            lower_eq_container("e", &items[0], alloc, depth + 1),
                        ],
                        alloc,
                    );
                }
            }
            let ch: Vec<OoxmlNode> = items
                .iter()
                .map(|it| lower_eq_container("e", it, alloc, depth + 1))
                .collect();
            omml_node("eqArr", ch, alloc)
        }
        EqNode::Displace { spaces } => omml_run(&" ".repeat(*spaces), alloc),
        EqNode::List { items } => {
            let mut ch = Vec::new();
            for (idx, it) in items.iter().enumerate() {
                if idx > 0 {
                    ch.push(omml_run(", ", alloc));
                }
                ch.extend(lower_eq_seq(it, alloc, depth + 1));
            }
            omml_node("box", vec![omml_node("e", ch, alloc)], alloc)
        }
    }
}

#[cfg(test)]
mod tests {
    use rocx_contracts::NodeId;

    use super::{eq_nodes_to_omml_element, eq_nodes_to_plain_text, parse_eq_field};
    use crate::limits::MAX_FIELD_EXPANSION_DEPTH;

    #[test]
    fn parse_and_lower_eq_switches_to_omml_and_text() {
        let nodes = parse_eq_field("\\f(a+1,b) + \\r(3,x) + \\s\\up2(n) + \\b\\bc\\{(y)").expect("eq");
        let plain = eq_nodes_to_plain_text(&nodes);
        assert!(plain.contains("(a+1/b)"));
        assert!(plain.contains("√("));
        assert!(plain.contains("^n"));

        let omml = eq_nodes_to_omml_element(&nodes, NodeId(100));
        assert_eq!(omml.local_name.as_ref(), "oMath");
        assert!(!omml.children.is_empty());

        let integral = parse_eq_field("\\i\\su(i=1,n,x_i)").expect("integral");
        let omml_int = eq_nodes_to_omml_element(&integral, NodeId(200));
        assert_eq!(omml_int.local_name.as_ref(), "oMath");

        let mat = parse_eq_field("\\a\\co2(1,2,3,4)").expect("array");
        let mat_txt = eq_nodes_to_plain_text(&mat);
        assert!(mat_txt.contains("1"));
        assert!(mat_txt.contains("4"));

        let over = parse_eq_field("\\o(a,^) \\d\\fo4()").expect("overstrike+displace");
        let omml_over = eq_nodes_to_omml_element(&over, NodeId(300));
        assert!(!omml_over.children.is_empty());
    }

    #[test]
    fn eq_parser_enforces_depth_limit() {
        let mut deeply = "x".to_owned();
        for _ in 0..=MAX_FIELD_EXPANSION_DEPTH + 2 {
            deeply = format!("\\f({deeply},2)");
        }
        assert!(parse_eq_field(&deeply).is_none());
    }
}
