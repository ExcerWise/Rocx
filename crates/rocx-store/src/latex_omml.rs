//! Pure-Rust bounded bidirectional LaTeX <-> OMML converter.

use std::fmt;
use std::sync::Arc;

use rocx_contracts::NodeId;

use crate::namespaces::{PrefixTag, XmlNamespace};
use crate::tree::{NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlText};
use crate::xml_util::is_valid_xml_text;

/// Maximum accepted LaTeX source byte length.
pub const MAX_LATEX_LEN: usize = 4_096;
/// Maximum allowed LaTeX nesting depth.
pub const MAX_LATEX_DEPTH: usize = 32;
/// Maximum allowed LaTeX AST nodes per equation.
pub const MAX_LATEX_NODES: usize = 1_024;

const MAX_REVERSE_OMML_DEPTH: usize = 64;
const MAX_REVERSE_OMML_NODES: usize = 4_096;

/// Error returned when parsing bounded LaTeX math fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatexError {
    /// Byte offset in the input LaTeX string where parsing failed.
    pub offset: usize,
    /// Human-readable error message.
    pub message: String,
}

impl fmt::Display for LatexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "LaTeX syntax error at offset {}: {}",
            self.offset, self.message
        )
    }
}

impl std::error::Error for LatexError {}

fn err_at(offset: usize, message: impl Into<String>) -> LatexError {
    LatexError {
        offset,
        message: message.into(),
    }
}

/// Primary LaTeX macro <-> Unicode symbol table (canonical macro first per codepoint).
const MATH_SYMBOLS: &[(&str, &str)] = &[
    // Greek lowercase
    ("alpha", "α"),
    ("beta", "β"),
    ("gamma", "γ"),
    ("delta", "δ"),
    ("epsilon", "ϵ"),
    ("varepsilon", "ε"),
    ("zeta", "ζ"),
    ("eta", "η"),
    ("theta", "θ"),
    ("vartheta", "ϑ"),
    ("iota", "ι"),
    ("kappa", "κ"),
    ("varkappa", "ϰ"),
    ("lambda", "λ"),
    ("mu", "μ"),
    ("nu", "ν"),
    ("xi", "ξ"),
    ("pi", "π"),
    ("varpi", "ϖ"),
    ("rho", "ρ"),
    ("varrho", "ϱ"),
    ("sigma", "σ"),
    ("varsigma", "ς"),
    ("tau", "τ"),
    ("upsilon", "υ"),
    ("phi", "ϕ"),
    ("varphi", "φ"),
    ("chi", "χ"),
    ("psi", "ψ"),
    ("omega", "ω"),
    ("digamma", "ϝ"),
    // Greek uppercase
    ("Gamma", "Γ"),
    ("Delta", "Δ"),
    ("Theta", "Θ"),
    ("Lambda", "Λ"),
    ("Xi", "Ξ"),
    ("Pi", "Π"),
    ("Sigma", "Σ"),
    ("Upsilon", "Υ"),
    ("Phi", "Φ"),
    ("Psi", "Ψ"),
    ("Omega", "Ω"),
    // Binary operators
    ("pm", "±"),
    ("mp", "∓"),
    ("times", "×"),
    ("div", "÷"),
    ("cdot", "⋅"),
    ("ast", "∗"),
    ("star", "⋆"),
    ("circ", "∘"),
    ("bullet", "∙"),
    ("oplus", "⊕"),
    ("ominus", "⊖"),
    ("otimes", "⊗"),
    ("oslash", "⊘"),
    ("odot", "⊙"),
    ("cup", "∪"),
    ("cap", "∩"),
    ("uplus", "⊎"),
    ("sqcap", "⊓"),
    ("sqcup", "⊔"),
    ("vee", "∨"),
    ("wedge", "∧"),
    ("setminus", "∖"),
    ("wr", "≀"),
    ("diamond", "⋄"),
    ("triangleleft", "◁"),
    ("triangleright", "▷"),
    ("dagger", "†"),
    ("ddagger", "‡"),
    ("amalg", "⨿"),
    // Relations
    ("leq", "≤"),
    ("geq", "≥"),
    ("neq", "≠"),
    ("approx", "≈"),
    ("equiv", "≡"),
    ("sim", "∼"),
    ("simeq", "≃"),
    ("cong", "≅"),
    ("propto", "∝"),
    ("ll", "≪"),
    ("gg", "≫"),
    ("prec", "≺"),
    ("succ", "≻"),
    ("preceq", "⪯"),
    ("succeq", "⪰"),
    ("subset", "⊂"),
    ("supset", "⊃"),
    ("subseteq", "⊆"),
    ("supseteq", "⊇"),
    ("subsetneq", "⊊"),
    ("supsetneq", "⊋"),
    ("sqsubset", "⊏"),
    ("sqsupset", "⊐"),
    ("sqsubseteq", "⊑"),
    ("sqsupseteq", "⊒"),
    ("in", "∈"),
    ("ni", "∋"),
    ("notin", "∉"),
    ("perp", "⊥"),
    ("parallel", "∥"),
    ("mid", "∣"),
    ("nmid", "∤"),
    ("vdash", "⊢"),
    ("dashv", "⊣"),
    ("models", "⊨"),
    ("asymp", "≍"),
    ("bowtie", "⋈"),
    ("triangleq", "≜"),
    ("doteq", "≐"),
    ("nless", "≮"),
    ("ngtr", "≯"),
    ("nleq", "≰"),
    ("ngeq", "≱"),
    ("nsim", "≁"),
    ("ncong", "≇"),
    ("nsubseteq", "⊈"),
    ("nsupseteq", "⊉"),
    // Arrows
    ("to", "→"),
    ("gets", "←"),
    ("leftrightarrow", "↔"),
    ("uparrow", "↑"),
    ("downarrow", "↓"),
    ("updownarrow", "↕"),
    ("mapsto", "↦"),
    ("longmapsto", "⟼"),
    ("longrightarrow", "⟶"),
    ("longleftarrow", "⟵"),
    ("longleftrightarrow", "⟷"),
    ("Rightarrow", "⇒"),
    ("Leftarrow", "⇐"),
    ("Leftrightarrow", "⇔"),
    ("Uparrow", "⇑"),
    ("Downarrow", "⇓"),
    ("Updownarrow", "⇕"),
    ("Longrightarrow", "⟹"),
    ("Longleftarrow", "⟸"),
    ("Longleftrightarrow", "⟺"),
    ("nearrow", "↗"),
    ("searrow", "↘"),
    ("swarrow", "↙"),
    ("nwarrow", "↖"),
    ("hookrightarrow", "↪"),
    ("hookleftarrow", "↩"),
    ("rightharpoonup", "⇀"),
    ("rightharpoondown", "⇁"),
    // Logic, calculus, and miscellaneous math symbols
    ("forall", "∀"),
    ("exists", "∃"),
    ("nexists", "∄"),
    ("neg", "¬"),
    ("top", "⊤"),
    ("emptyset", "∅"),
    ("nabla", "∇"),
    ("partial", "∂"),
    ("infty", "∞"),
    ("aleph", "ℵ"),
    ("beth", "ℶ"),
    ("hbar", "ℏ"),
    ("ell", "ℓ"),
    ("wp", "℘"),
    ("Re", "ℜ"),
    ("Im", "ℑ"),
    ("angle", "∠"),
    ("measuredangle", "∡"),
    ("triangle", "△"),
    ("square", "□"),
    ("blacksquare", "■"),
    ("cdots", "⋯"),
    ("ldots", "…"),
    ("vdots", "⋮"),
    ("ddots", "⋱"),
    ("prime", "′"),
    ("degree", "°"),
    ("therefore", "∴"),
    ("because", "∵"),
    ("checkmark", "✓"),
    ("langle", "⟨"),
    ("rangle", "⟩"),
    ("lfloor", "⌊"),
    ("rfloor", "⌋"),
    ("lceil", "⌈"),
    ("rceil", "⌉"),
];

const SYMBOL_ALIASES: &[(&str, &str)] = &[
    ("le", "≤"),
    ("ge", "≥"),
    ("ne", "≠"),
    ("rightarrow", "→"),
    ("leftarrow", "←"),
    ("implies", "⇒"),
    ("iff", "⇔"),
    ("land", "∧"),
    ("lor", "∨"),
    ("lnot", "¬"),
    ("owns", "∋"),
    ("dots", "…"),
    ("varnothing", "∅"),
    ("bot", "⊥"),
    ("vert", "|"),
    ("Vert", "‖"),
    ("quad", "\u{2001}"),
    ("qquad", "\u{2001}\u{2001}"),
];

/// `(macro_name, unicode_char, default_und_ovr)`
const NARY_OPS: &[(&str, &str, bool)] = &[
    ("sum", "∑", true),
    ("prod", "∏", true),
    ("coprod", "∐", true),
    ("int", "∫", false),
    ("iint", "∬", false),
    ("iiint", "∭", false),
    ("oint", "∮", false),
    ("bigcup", "⋃", true),
    ("bigcap", "⋂", true),
    ("bigoplus", "⨁", true),
    ("bigotimes", "⨂", true),
    ("bigvee", "⋁", true),
    ("bigwedge", "⋀", true),
];

const MATH_FUNCTIONS: &[&str] = &[
    "sin", "cos", "tan", "cot", "sec", "csc", "arcsin", "arccos", "arctan", "sinh", "cosh", "tanh",
    "coth", "log", "ln", "lg", "exp", "lim", "max", "min", "sup", "inf", "det", "gcd", "arg",
    "deg", "dim", "hom", "ker", "Pr",
];

const LIMIT_FUNCTIONS: &[&str] = &["lim", "max", "min", "sup", "inf", "det", "gcd", "Pr"];

const ACCENTS: &[(&str, &str)] = &[
    ("hat", "\u{0302}"),
    ("tilde", "\u{0303}"),
    ("bar", "\u{0304}"),
    ("vec", "\u{20D7}"),
    ("dot", "\u{0307}"),
    ("ddot", "\u{0308}"),
    ("acute", "\u{0301}"),
    ("grave", "\u{0300}"),
    ("breve", "\u{0306}"),
    ("check", "\u{030C}"),
];

const UNESCAPED_DELIMITERS: &[(&str, &str)] = &[
    ("(", "("),
    (")", ")"),
    ("[", "["),
    ("]", "]"),
    ("|", "|"),
    ("‖", "‖"),
    (".", ""),
];

const ESCAPED_DELIMITERS: &[(&str, &str)] = &[
    ("{", "{"),
    ("}", "}"),
    ("|", "‖"),
    ("vert", "|"),
    ("Vert", "‖"),
    ("langle", "⟨"),
    ("rangle", "⟩"),
    ("lfloor", "⌊"),
    ("rfloor", "⌋"),
    ("lceil", "⌈"),
    ("rceil", "⌉"),
];

const ENVIRONMENTS: &[&str] = &[
    "matrix",
    "pmatrix",
    "bmatrix",
    "Bmatrix",
    "vmatrix",
    "Vmatrix",
    "cases",
    "aligned",
    "align",
    "align*",
    "eqnarray",
    "eqnarray*",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RunFormat {
    style: MathRunStyle,
    color: Option<[u8; 3]>,
}

impl Default for RunFormat {
    fn default() -> Self {
        Self {
            style: MathRunStyle::Default,
            color: None,
        }
    }
}

impl RunFormat {
    const fn with_style(self, style: MathRunStyle) -> Self {
        Self {
            style,
            color: self.color,
        }
    }

    const fn with_bold(self) -> Self {
        Self {
            style: self.style.with_bold(),
            color: self.color,
        }
    }

    const fn with_italic(self) -> Self {
        Self {
            style: self.style.with_italic(),
            color: self.color,
        }
    }

    const fn with_color(self, color: [u8; 3]) -> Self {
        Self {
            style: self.style,
            color: Some(color),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PhantomKind {
    Phantom,
    HPhantom,
    VPhantom,
    Smash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BorderBoxKind {
    Boxed,
    Cancel,
    Bcancel,
    Xcancel,
    Sout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MathRunStyle {
    Default,
    Plain,
    Bold,
    Italic,
    BoldItalic,
    DoubleStruck,
    Script,
    SansSerif,
    Monospace,
    Fraktur,
    Text,
}

impl MathRunStyle {
    const fn with_bold(self) -> Self {
        match self {
            Self::Italic | Self::BoldItalic => Self::BoldItalic,
            _ => Self::Bold,
        }
    }

    const fn with_italic(self) -> Self {
        match self {
            Self::Bold | Self::BoldItalic => Self::BoldItalic,
            _ => Self::Italic,
        }
    }
}

#[derive(Debug, Clone)]
enum MathNode {
    Run {
        text: String,
        fmt: RunFormat,
    },
    Func {
        name: String,
        color: Option<[u8; 3]>,
    },
    Group(Vec<MathNode>),
    EmptyGroup,
    Fraction {
        num: Vec<MathNode>,
        den: Vec<MathNode>,
        no_bar: bool,
    },
    Radical {
        deg: Option<Vec<MathNode>>,
        body: Vec<MathNode>,
    },
    Script {
        base: Vec<MathNode>,
        sub: Option<Vec<MathNode>>,
        sup: Option<Vec<MathNode>>,
    },
    PreScript {
        sub: Option<Vec<MathNode>>,
        sup: Option<Vec<MathNode>>,
        base: Vec<MathNode>,
    },
    Nary {
        chr: &'static str,
        und_ovr: bool,
        sub: Option<Vec<MathNode>>,
        sup: Option<Vec<MathNode>>,
        body: Vec<MathNode>,
    },
    Delim {
        beg: &'static str,
        end: &'static str,
        sep: &'static str,
        segments: Vec<Vec<MathNode>>,
    },
    Matrix {
        rows: Vec<Vec<Vec<MathNode>>>,
        left_align: bool,
    },
    EqArr {
        rows: Vec<Vec<MathNode>>,
    },
    AlignMark,
    Accent {
        chr: &'static str,
        body: Vec<MathNode>,
    },
    Bar {
        bottom: bool,
        body: Vec<MathNode>,
    },
    GroupChr {
        top: bool,
        chr: &'static str,
        body: Vec<MathNode>,
        lim: Option<Vec<MathNode>>,
    },
    Lim {
        upper: bool,
        base: Vec<MathNode>,
        lim: Vec<MathNode>,
    },
    BorderBox {
        kind: BorderBoxKind,
        body: Vec<MathNode>,
    },
    Phantom {
        kind: PhantomKind,
        body: Vec<MathNode>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopKind<'a> {
    Eof,
    CloseBrace,
    RightDelim,
    CellDelim(&'a str),
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    nodes: usize,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            nodes: 0,
        }
    }

    fn bump_node(&mut self, offset: usize) -> Result<(), LatexError> {
        self.nodes += 1;
        if self.nodes > MAX_LATEX_NODES {
            return Err(err_at(
                offset,
                format!("LaTeX expression exceeds maximum node budget ({MAX_LATEX_NODES})"),
            ));
        }
        Ok(())
    }

    fn check_depth(depth: usize, offset: usize) -> Result<(), LatexError> {
        if depth > MAX_LATEX_DEPTH {
            return Err(err_at(
                offset,
                format!("LaTeX nesting depth exceeds maximum ({MAX_LATEX_DEPTH})"),
            ));
        }
        Ok(())
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek_char(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn next_char(&mut self) -> Option<char> {
        let ch = self.peek_char()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.peek_char() {
            if ch.is_whitespace() {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    fn peek_command_name(&self) -> Option<&'a str> {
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

    fn read_command_name(&mut self) -> Option<(&'a str, usize)> {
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

    fn at_stop(&self, stop: StopKind<'_>) -> bool {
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

    fn parse_sequence(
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

    fn try_parse_color_declaration(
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

    fn unexpected_eof_err(&self, stop: StopKind<'_>) -> LatexError {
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

    fn try_attach_prescript(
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

    fn parse_scripted_atom(
        &mut self,
        depth: usize,
        fmt: RunFormat,
    ) -> Result<MathNode, LatexError> {
        let atom = self.parse_atom(depth, fmt)?;
        self.attach_post_scripts(atom, depth, fmt)
    }

    fn attach_post_scripts(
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

    fn parse_arg_nodes(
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

    fn parse_atom(&mut self, depth: usize, fmt: RunFormat) -> Result<MathNode, LatexError> {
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

    fn parse_command(&mut self, depth: usize, fmt: RunFormat) -> Result<MathNode, LatexError> {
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

    fn try_parse_escaped_or_space_cmd(&self, cmd: &str, fmt: RunFormat) -> Option<MathNode> {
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

    fn parse_structured_command(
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
            "mathbb" => Ok(MathNode::Group(
                self.parse_arg_nodes(depth + 1, fmt.with_style(MathRunStyle::DoubleStruck))?,
            )),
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

    fn parse_text_arg(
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

    fn parse_radical(&mut self, depth: usize, fmt: RunFormat) -> Result<MathNode, LatexError> {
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

    fn scan_bracket_inner(&mut self, start: usize) -> Result<&'a str, LatexError> {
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

    fn parse_nary(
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

    fn parse_nary_body(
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

    fn at_nary_stop_token(&self) -> bool {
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

    fn parse_delim_token(&mut self) -> Result<&'static str, LatexError> {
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

    fn parse_delimited(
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

    fn read_braced_ident(&mut self, context: &str) -> Result<String, LatexError> {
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

    fn parse_environment(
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

fn wrap_matrix_delimiter(env: &str, matrix: MathNode) -> MathNode {
    let (beg, end) = match env {
        "pmatrix" => ("(", ")"),
        "bmatrix" => ("[", "]"),
        "Bmatrix" => ("{", "}"),
        "vmatrix" => ("|", "|"),
        "Vmatrix" => ("‖", "‖"),
        "cases" => ("{", ""),
        _ => return matrix,
    };
    MathNode::Delim {
        beg,
        end,
        sep: "|",
        segments: vec![vec![matrix]],
    }
}

fn lookup_symbol_unicode(cmd: &str) -> Option<&'static str> {
    MATH_SYMBOLS
        .iter()
        .chain(SYMBOL_ALIASES.iter())
        .find(|&&(k, _)| k == cmd)
        .map(|&(_, v)| v)
}

/// Converts bounded LaTeX math `source` into an OMML `<m:oMath>` or `<m:oMathPara>` element.
pub fn latex_to_omml(
    source: &str,
    display: bool,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, LatexError> {
    if source.len() > MAX_LATEX_LEN {
        return Err(err_at(
            MAX_LATEX_LEN,
            format!("LaTeX source exceeds maximum length ({MAX_LATEX_LEN} bytes)"),
        ));
    }
    if !is_valid_xml_text(source) {
        return Err(err_at(
            0,
            "LaTeX source contains invalid XML 1.0 characters",
        ));
    }
    if source.trim().is_empty() {
        return Err(err_at(0, "empty LaTeX equation"));
    }

    let mut parser = Parser::new(source);
    let nodes = parser.parse_sequence(0, RunFormat::default(), StopKind::Eof)?;
    if nodes.is_empty() {
        return Err(err_at(0, "empty LaTeX equation"));
    }

    let children = build_omml_nodes(&nodes, alloc);
    let omath = omml_elem(alloc.alloc(), "oMath", Vec::new(), children);
    Ok(wrap_omath_display(omath, display, alloc))
}

/// Wraps plain mathematical `text` into an OMML `<m:oMath>` or display `<m:oMathPara>` element.
#[must_use]
pub fn linear_text_to_omml(
    text: &str,
    display: bool,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let txt_leaf = OoxmlNode::Text(Arc::new(OoxmlText {
        id: alloc.alloc(),
        value: text.into(),
    }));
    let m_t = omml_elem(alloc.alloc(), "t", Vec::new(), vec![txt_leaf]);
    let m_r = omml_elem(
        alloc.alloc(),
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(m_t)],
    );
    let omath = omml_elem(
        alloc.alloc(),
        "oMath",
        Vec::new(),
        vec![OoxmlNode::Element(m_r)],
    );
    wrap_omath_display(omath, display, alloc)
}

fn wrap_omath_display(
    omath: Arc<OoxmlElement>,
    display: bool,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if display {
        omml_elem(
            alloc.alloc(),
            "oMathPara",
            Vec::new(),
            vec![OoxmlNode::Element(omath)],
        )
    } else {
        omath
    }
}

fn omml_attr(name: &str, value: &str) -> OoxmlAttribute {
    OoxmlAttribute {
        namespace: XmlNamespace::Omml,
        local_name: Arc::from(name),
        prefix: Some(Arc::from("m")),
        value: Box::from(value),
    }
}

fn omml_elem(
    id: NodeId,
    local_name: &str,
    attributes: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id,
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::M,
        namespace: XmlNamespace::Omml,
        local_name: Arc::from(local_name),
        meta: None,
        attributes: attributes.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

fn omml_node(
    local_name: &str,
    attributes: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    OoxmlNode::Element(omml_elem(alloc.alloc(), local_name, attributes, children))
}

fn omml_val_child(local_name: &str, val: &str, alloc: &mut NodeIdAllocator) -> OoxmlNode {
    omml_node(local_name, vec![omml_attr("val", val)], Vec::new(), alloc)
}

fn build_rpr(style: MathRunStyle, alloc: &mut NodeIdAllocator) -> Option<OoxmlNode> {
    let children = match style {
        MathRunStyle::Default => return None,
        MathRunStyle::Plain => vec![omml_val_child("sty", "p", alloc)],
        MathRunStyle::Bold => vec![omml_val_child("sty", "b", alloc)],
        MathRunStyle::Italic => vec![omml_val_child("sty", "i", alloc)],
        MathRunStyle::BoldItalic => vec![omml_val_child("sty", "bi", alloc)],
        MathRunStyle::DoubleStruck => vec![
            omml_val_child("scr", "double-struck", alloc),
            omml_val_child("sty", "p", alloc),
        ],
        MathRunStyle::Script => vec![
            omml_val_child("scr", "script", alloc),
            omml_val_child("sty", "p", alloc),
        ],
        MathRunStyle::SansSerif => vec![
            omml_val_child("scr", "sans-serif", alloc),
            omml_val_child("sty", "p", alloc),
        ],
        MathRunStyle::Monospace => vec![
            omml_val_child("scr", "monospace", alloc),
            omml_val_child("sty", "p", alloc),
        ],
        MathRunStyle::Fraktur => vec![
            omml_val_child("scr", "fraktur", alloc),
            omml_val_child("sty", "p", alloc),
        ],
        MathRunStyle::Text => vec![
            omml_node("nor", Vec::new(), Vec::new(), alloc),
            omml_val_child("sty", "p", alloc),
        ],
    };
    Some(omml_node("rPr", Vec::new(), children, alloc))
}

fn wml_elem(
    id: NodeId,
    local_name: &str,
    attributes: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id,
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(local_name),
        meta: None,
        attributes: attributes.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

fn wml_val_attr(val: &str) -> OoxmlAttribute {
    OoxmlAttribute {
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("val"),
        prefix: Some(Arc::from("w")),
        value: Box::from(val),
    }
}

fn build_w_rpr_color(color: Option<[u8; 3]>, alloc: &mut NodeIdAllocator) -> Option<OoxmlNode> {
    let [r, g, b] = color?;
    let hex = format!("{r:02X}{g:02X}{b:02X}");
    let color_node = OoxmlNode::Element(wml_elem(
        alloc.alloc(),
        "color",
        vec![wml_val_attr(&hex)],
        Vec::new(),
    ));
    Some(OoxmlNode::Element(wml_elem(
        alloc.alloc(),
        "rPr",
        Vec::new(),
        vec![color_node],
    )))
}

fn build_math_run(text: &str, fmt: RunFormat, alloc: &mut NodeIdAllocator) -> OoxmlNode {
    let t_leaf = Arc::new(OoxmlText {
        id: alloc.alloc(),
        value: text.into(),
    });
    let mut t_attrs = Vec::new();
    if text.starts_with(char::is_whitespace) || text.ends_with(char::is_whitespace) {
        t_attrs.push(OoxmlAttribute {
            namespace: XmlNamespace::Xml,
            local_name: Arc::from("space"),
            prefix: Some(Arc::from("xml")),
            value: Box::from("preserve"),
        });
    }
    let t_elem = omml_node("t", t_attrs, vec![OoxmlNode::Text(t_leaf)], alloc);
    let mut r_children = Vec::with_capacity(3);
    if let Some(rpr) = build_rpr(fmt.style, alloc) {
        r_children.push(rpr);
    }
    if let Some(wrpr) = build_w_rpr_color(fmt.color, alloc) {
        r_children.push(wrpr);
    }
    r_children.push(t_elem);
    omml_node("r", Vec::new(), r_children, alloc)
}

fn flush_pending_run(
    pending: &mut Option<(String, RunFormat)>,
    out: &mut Vec<OoxmlNode>,
    alloc: &mut NodeIdAllocator,
) {
    if let Some((text, fmt)) = pending.take()
        && !text.is_empty()
    {
        out.push(build_math_run(&text, fmt, alloc));
    }
}

fn build_omml_nodes(nodes: &[MathNode], alloc: &mut NodeIdAllocator) -> Vec<OoxmlNode> {
    let mut out = Vec::new();
    let mut pending: Option<(String, RunFormat)> = None;
    for node in nodes {
        match node {
            MathNode::Run { text, fmt } => {
                if let Some((buf, prev_fmt)) = &mut pending
                    && *prev_fmt == *fmt
                {
                    buf.push_str(text);
                    continue;
                }
                flush_pending_run(&mut pending, &mut out, alloc);
                pending = Some((text.clone(), *fmt));
            }
            MathNode::Group(inner) => {
                flush_pending_run(&mut pending, &mut out, alloc);
                out.extend(build_omml_nodes(inner, alloc));
            }
            MathNode::EmptyGroup => {}
            other => {
                flush_pending_run(&mut pending, &mut out, alloc);
                out.push(build_omml_single(other, alloc));
            }
        }
    }
    flush_pending_run(&mut pending, &mut out, alloc);
    out
}

fn build_omml_container(local: &str, nodes: &[MathNode], alloc: &mut NodeIdAllocator) -> OoxmlNode {
    let children = build_omml_nodes(nodes, alloc);
    omml_node(local, Vec::new(), children, alloc)
}

fn build_omml_single(node: &MathNode, alloc: &mut NodeIdAllocator) -> OoxmlNode {
    match node {
        MathNode::Func { name, color } => build_math_run(
            name,
            RunFormat {
                style: MathRunStyle::Plain,
                color: *color,
            },
            alloc,
        ),
        MathNode::Fraction { num, den, no_bar } => build_omml_fraction(num, den, *no_bar, alloc),
        MathNode::Radical { deg, body } => build_omml_radical(deg.as_deref(), body, alloc),
        MathNode::Script { base, sub, sup } => {
            build_omml_script(base, sub.as_deref(), sup.as_deref(), alloc)
        }
        MathNode::PreScript { sub, sup, base } => {
            build_omml_prescript(sub.as_deref(), sup.as_deref(), base, alloc)
        }
        MathNode::Nary {
            chr,
            und_ovr,
            sub,
            sup,
            body,
        } => build_omml_nary(chr, *und_ovr, sub.as_deref(), sup.as_deref(), body, alloc),
        MathNode::Delim {
            beg,
            end,
            sep,
            segments,
        } => build_omml_delim(beg, end, sep, segments, alloc),
        MathNode::Matrix { rows, left_align } => build_omml_matrix(rows, *left_align, alloc),
        MathNode::EqArr { rows } => {
            let children = rows
                .iter()
                .map(|r| build_omml_container("e", r, alloc))
                .collect();
            omml_node("eqArr", Vec::new(), children, alloc)
        }
        MathNode::AlignMark => omml_node("aln", Vec::new(), Vec::new(), alloc),
        MathNode::Accent { chr, body } => omml_node(
            "acc",
            Vec::new(),
            vec![
                omml_node(
                    "accPr",
                    Vec::new(),
                    vec![omml_val_child("chr", chr, alloc)],
                    alloc,
                ),
                build_omml_container("e", body, alloc),
            ],
            alloc,
        ),
        MathNode::Bar { bottom, body } => omml_node(
            "bar",
            Vec::new(),
            vec![
                omml_node(
                    "barPr",
                    Vec::new(),
                    vec![omml_val_child(
                        "pos",
                        if *bottom { "bot" } else { "top" },
                        alloc,
                    )],
                    alloc,
                ),
                build_omml_container("e", body, alloc),
            ],
            alloc,
        ),
        MathNode::GroupChr {
            top,
            chr,
            body,
            lim,
        } => build_omml_group_chr(*top, chr, body, lim.as_deref(), alloc),
        MathNode::Lim { upper, base, lim } => omml_node(
            if *upper { "limUpp" } else { "limLow" },
            Vec::new(),
            vec![
                build_omml_container("e", base, alloc),
                build_omml_container("lim", lim, alloc),
            ],
            alloc,
        ),
        MathNode::BorderBox { kind, body } => build_omml_border_box(*kind, body, alloc),
        MathNode::Phantom { kind, body } => build_omml_phantom(*kind, body, alloc),
        MathNode::Run { text, fmt } => build_math_run(text, *fmt, alloc),
        MathNode::Group(inner) => build_omml_container("box", inner, alloc),
        MathNode::EmptyGroup => build_math_run("", RunFormat::default(), alloc),
    }
}

fn build_omml_border_box(
    kind: BorderBoxKind,
    body: &[MathNode],
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let mut children = Vec::with_capacity(2);
    if kind != BorderBoxKind::Boxed {
        let mut pr = vec![
            omml_val_child("hideTop", "1", alloc),
            omml_val_child("hideBot", "1", alloc),
            omml_val_child("hideLeft", "1", alloc),
            omml_val_child("hideRight", "1", alloc),
        ];
        match kind {
            BorderBoxKind::Boxed => {}
            BorderBoxKind::Cancel => pr.push(omml_val_child("strikeBLTR", "1", alloc)),
            BorderBoxKind::Bcancel => pr.push(omml_val_child("strikeTLBR", "1", alloc)),
            BorderBoxKind::Xcancel => {
                pr.push(omml_val_child("strikeBLTR", "1", alloc));
                pr.push(omml_val_child("strikeTLBR", "1", alloc));
            }
            BorderBoxKind::Sout => pr.push(omml_val_child("strikeH", "1", alloc)),
        }
        children.push(omml_node("borderBoxPr", Vec::new(), pr, alloc));
    }
    children.push(build_omml_container("e", body, alloc));
    omml_node("borderBox", Vec::new(), children, alloc)
}

fn build_omml_phantom(
    kind: PhantomKind,
    body: &[MathNode],
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let mut children = Vec::with_capacity(2);
    let pr = match kind {
        PhantomKind::Phantom => Vec::new(),
        PhantomKind::HPhantom => vec![
            omml_val_child("zeroAsc", "1", alloc),
            omml_val_child("zeroDesc", "1", alloc),
        ],
        PhantomKind::VPhantom => vec![omml_val_child("zeroWid", "1", alloc)],
        PhantomKind::Smash => vec![
            omml_val_child("show", "1", alloc),
            omml_val_child("zeroAsc", "1", alloc),
            omml_val_child("zeroDesc", "1", alloc),
        ],
    };
    if !pr.is_empty() {
        children.push(omml_node("phantPr", Vec::new(), pr, alloc));
    }
    children.push(build_omml_container("e", body, alloc));
    omml_node("phant", Vec::new(), children, alloc)
}

fn build_omml_fraction(
    num: &[MathNode],
    den: &[MathNode],
    no_bar: bool,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let mut children = Vec::with_capacity(3);
    if no_bar {
        children.push(omml_node(
            "fPr",
            Vec::new(),
            vec![omml_val_child("type", "noBar", alloc)],
            alloc,
        ));
    }
    children.push(build_omml_container("num", num, alloc));
    children.push(build_omml_container("den", den, alloc));
    omml_node("f", Vec::new(), children, alloc)
}

fn build_omml_radical(
    deg: Option<&[MathNode]>,
    body: &[MathNode],
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let mut children = Vec::with_capacity(3);
    if let Some(d) = deg {
        children.push(build_omml_container("deg", d, alloc));
    } else {
        children.push(omml_node(
            "radPr",
            Vec::new(),
            vec![omml_val_child("degHide", "1", alloc)],
            alloc,
        ));
        children.push(omml_node("deg", Vec::new(), Vec::new(), alloc));
    }
    children.push(build_omml_container("e", body, alloc));
    omml_node("rad", Vec::new(), children, alloc)
}

fn build_omml_script(
    base: &[MathNode],
    sub: Option<&[MathNode]>,
    sup: Option<&[MathNode]>,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    match (sub, sup) {
        (Some(sb), Some(sp)) => omml_node(
            "sSubSup",
            Vec::new(),
            vec![
                build_omml_container("e", base, alloc),
                build_omml_container("sub", sb, alloc),
                build_omml_container("sup", sp, alloc),
            ],
            alloc,
        ),
        (Some(sb), None) => omml_node(
            "sSub",
            Vec::new(),
            vec![
                build_omml_container("e", base, alloc),
                build_omml_container("sub", sb, alloc),
            ],
            alloc,
        ),
        (None, Some(sp)) => omml_node(
            "sSup",
            Vec::new(),
            vec![
                build_omml_container("e", base, alloc),
                build_omml_container("sup", sp, alloc),
            ],
            alloc,
        ),
        (None, None) => build_omml_container("e", base, alloc),
    }
}

fn build_omml_prescript(
    sub: Option<&[MathNode]>,
    sup: Option<&[MathNode]>,
    base: &[MathNode],
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    omml_node(
        "sPre",
        Vec::new(),
        vec![
            build_omml_container("sub", sub.unwrap_or(&[]), alloc),
            build_omml_container("sup", sup.unwrap_or(&[]), alloc),
            build_omml_container("e", base, alloc),
        ],
        alloc,
    )
}

fn build_omml_nary(
    chr: &str,
    und_ovr: bool,
    sub: Option<&[MathNode]>,
    sup: Option<&[MathNode]>,
    body: &[MathNode],
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let mut pr_children = vec![
        omml_val_child("chr", chr, alloc),
        omml_val_child("limLoc", if und_ovr { "undOvr" } else { "subSup" }, alloc),
    ];
    if sub.is_none() {
        pr_children.push(omml_val_child("subHide", "1", alloc));
    }
    if sup.is_none() {
        pr_children.push(omml_val_child("supHide", "1", alloc));
    }
    omml_node(
        "nary",
        Vec::new(),
        vec![
            omml_node("naryPr", Vec::new(), pr_children, alloc),
            build_omml_container("sub", sub.unwrap_or(&[]), alloc),
            build_omml_container("sup", sup.unwrap_or(&[]), alloc),
            build_omml_container("e", body, alloc),
        ],
        alloc,
    )
}

fn build_omml_delim(
    beg: &str,
    end: &str,
    sep: &str,
    segments: &[Vec<MathNode>],
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let mut pr = vec![
        omml_val_child("begChr", beg, alloc),
        omml_val_child("endChr", end, alloc),
    ];
    if segments.len() > 1 {
        pr.push(omml_val_child("sepChr", sep, alloc));
    }
    let mut children = Vec::with_capacity(segments.len() + 1);
    children.push(omml_node("dPr", Vec::new(), pr, alloc));
    for seg in segments {
        children.push(build_omml_container("e", seg, alloc));
    }
    omml_node("d", Vec::new(), children, alloc)
}

fn build_omml_matrix(
    rows: &[Vec<Vec<MathNode>>],
    left_align: bool,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let mut children = Vec::with_capacity(rows.len() + 1);
    if left_align {
        let col_count = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let mc = omml_node(
            "mc",
            Vec::new(),
            vec![omml_node(
                "mcPr",
                Vec::new(),
                vec![
                    omml_val_child("count", &col_count.to_string(), alloc),
                    omml_val_child("mcJc", "left", alloc),
                ],
                alloc,
            )],
            alloc,
        );
        children.push(omml_node(
            "mPr",
            Vec::new(),
            vec![omml_node("mcs", Vec::new(), vec![mc], alloc)],
            alloc,
        ));
    }
    for row in rows {
        let cells = row
            .iter()
            .map(|c| build_omml_container("e", c, alloc))
            .collect();
        children.push(omml_node("mr", Vec::new(), cells, alloc));
    }
    omml_node("m", Vec::new(), children, alloc)
}

fn build_omml_group_chr(
    top: bool,
    chr: &str,
    body: &[MathNode],
    lim: Option<&[MathNode]>,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let grp = omml_node(
        "groupChr",
        Vec::new(),
        vec![
            omml_node(
                "groupChrPr",
                Vec::new(),
                vec![
                    omml_val_child("chr", chr, alloc),
                    omml_val_child("pos", if top { "top" } else { "bot" }, alloc),
                    omml_val_child("vertJc", if top { "bot" } else { "top" }, alloc),
                ],
                alloc,
            ),
            build_omml_container("e", body, alloc),
        ],
        alloc,
    );
    if let Some(l) = lim {
        omml_node(
            if top { "limUpp" } else { "limLow" },
            Vec::new(),
            vec![
                omml_node("e", Vec::new(), vec![grp], alloc),
                build_omml_container("lim", l, alloc),
            ],
            alloc,
        )
    } else {
        grp
    }
}

// ---------------------------------------------------------------------------
// Reverse serializer: OMML -> LaTeX
// ---------------------------------------------------------------------------

struct ReverseCtx {
    visited: usize,
    out: String,
}

impl ReverseCtx {
    fn new() -> Self {
        Self {
            visited: 0,
            out: String::new(),
        }
    }

    fn push_str(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        if ends_with_alpha_macro(&self.out)
            && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        {
            self.out.push(' ');
        }
        self.out.push_str(s);
    }

    fn push_wrapped_arg(&mut self, inner: &str) {
        self.out.push('{');
        self.out.push_str(inner);
        self.out.push('}');
    }

    fn push_script(&mut self, prefix: char, inner: &str) {
        self.out.push(prefix);
        if is_bare_script_token(inner) {
            self.out.push_str(inner);
        } else {
            self.push_wrapped_arg(inner);
        }
    }
}

fn ends_with_alpha_macro(s: &str) -> bool {
    let Some(pos) = s.rfind('\\') else {
        return false;
    };
    let tail = &s[pos + 1..];
    !tail.is_empty() && tail.chars().all(|c| c.is_ascii_alphabetic())
}

fn is_bare_script_token(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphanumeric() => chars.next().is_none(),
        Some('\\') => {
            let rest = &s[1..];
            !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphabetic())
        }
        _ => false,
    }
}

/// Converts an OMML `<m:oMath>` or `<m:oMathPara>` element tree back into clean LaTeX math source.
#[must_use]
pub fn omml_to_latex(elem: &OoxmlElement) -> String {
    let mut ctx = ReverseCtx::new();
    if elem.local_name.as_ref() == "oMathPara" {
        let maths: Vec<&OoxmlElement> = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(Arc::as_ref)
            .filter(|e| e.local_name.as_ref() == "oMath")
            .collect();
        if maths.len() > 1 {
            ctx.push_str(r"\begin{aligned} ");
            for (idx, m) in maths.iter().enumerate() {
                if idx > 0 {
                    ctx.push_str(r" \\ ");
                }
                emit_omml_children(m, 0, &mut ctx);
            }
            ctx.push_str(r" \end{aligned}");
            return ctx.out;
        }
        for m in maths {
            emit_omml_children(m, 0, &mut ctx);
        }
        return ctx.out;
    }
    emit_omml_node(elem, 0, &mut ctx);
    ctx.out
}

fn emit_sub_to_string(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) -> String {
    let mut sub = ReverseCtx {
        visited: ctx.visited,
        out: String::new(),
    };
    emit_omml_children(el, depth + 1, &mut sub);
    ctx.visited = sub.visited;
    sub.out
}

fn emit_omml_children(container: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
    if depth >= MAX_REVERSE_OMML_DEPTH || ctx.visited >= MAX_REVERSE_OMML_NODES {
        return;
    }
    for ch in &container.children {
        if let OoxmlNode::Element(ce) = ch {
            if is_omml_pr_tag(ce.local_name.as_ref()) {
                continue;
            }
            emit_omml_node(ce, depth + 1, ctx);
        }
    }
}

fn emit_omml_node(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
    ctx.visited += 1;
    if depth >= MAX_REVERSE_OMML_DEPTH || ctx.visited >= MAX_REVERSE_OMML_NODES {
        return;
    }
    match el.local_name.as_ref() {
        "oMath" | "box" | "e" | "num" | "den" | "sup" | "sub" | "deg" | "fName" | "lim" => {
            emit_omml_children(el, depth, ctx);
        }
        "r" => emit_math_run_latex(el, ctx),
        "t" => emit_math_text_latex(&collect_text_of(el), false, ctx),
        "aln" => ctx.push_str(" & "),
        "f" => emit_fraction_latex(el, depth, ctx),
        "rad" => emit_radical_latex(el, depth, ctx),
        "sSup" => emit_script_latex(el, depth, ctx, false, true),
        "sSub" => emit_script_latex(el, depth, ctx, true, false),
        "sSubSup" => emit_script_latex(el, depth, ctx, true, true),
        "sPre" => emit_prescript_latex(el, depth, ctx),
        "nary" => emit_nary_latex(el, depth, ctx),
        "d" => emit_delim_latex(el, depth, ctx),
        "m" => emit_matrix_latex(el, "matrix", depth, ctx),
        "eqArr" => emit_eq_arr_latex(el, "aligned", depth, ctx),
        "acc" => emit_accent_latex(el, depth, ctx),
        "bar" => emit_bar_latex(el, depth, ctx),
        "groupChr" => emit_group_chr_latex(el, depth, ctx, None),
        "limLow" => emit_lim_latex(el, depth, ctx, false),
        "limUpp" => emit_lim_latex(el, depth, ctx, true),
        "func" => {
            if let Some(f) = find_child(el, "fName") {
                emit_omml_children(f, depth + 1, ctx);
            }
            if let Some(e) = find_child(el, "e") {
                let s = emit_sub_to_string(e, depth, ctx);
                if !s.is_empty() {
                    if !s.starts_with(['(', '[', '{']) {
                        ctx.push_str(" ");
                    }
                    ctx.push_str(&s);
                }
            }
        }
        "borderBox" => emit_border_box_latex(el, depth, ctx),
        "phant" => emit_phantom_latex(el, depth, ctx),
        _ => emit_omml_children(el, depth, ctx),
    }
}

fn emit_border_box_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
    let inner = find_child(el, "e")
        .map(|e| emit_sub_to_string(e, depth, ctx))
        .unwrap_or_default();
    let pr = find_child(el, "borderBoxPr");
    let flag = |name: &str| pr.and_then(|p| find_child(p, name)).is_some_and(on_off_attr);
    let all_hidden =
        flag("hideTop") && flag("hideBot") && flag("hideLeft") && flag("hideRight");
    let macro_name = if all_hidden && flag("strikeBLTR") && flag("strikeTLBR") {
        r"\xcancel"
    } else if all_hidden && flag("strikeBLTR") {
        r"\cancel"
    } else if all_hidden && flag("strikeTLBR") {
        r"\bcancel"
    } else if all_hidden && flag("strikeH") {
        r"\sout"
    } else {
        r"\boxed"
    };
    ctx.push_str(macro_name);
    ctx.push_wrapped_arg(&inner);
}

fn emit_phantom_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
    let inner = find_child(el, "e")
        .map(|e| emit_sub_to_string(e, depth, ctx))
        .unwrap_or_default();
    let pr = find_child(el, "phantPr");
    let flag = |name: &str| pr.and_then(|p| find_child(p, name)).is_some_and(on_off_attr);
    let show = flag("show");
    let zero_wid = flag("zeroWid");
    let zero_asc = flag("zeroAsc");
    let zero_desc = flag("zeroDesc");
    let macro_name = if show && (zero_asc || zero_desc) {
        r"\smash"
    } else if !show && zero_wid && !zero_asc && !zero_desc {
        r"\vphantom"
    } else if !show && !zero_wid && (zero_asc || zero_desc) {
        r"\hphantom"
    } else {
        r"\phantom"
    };
    ctx.push_str(macro_name);
    ctx.push_wrapped_arg(&inner);
}

fn emit_math_run_latex(el: &OoxmlElement, ctx: &mut ReverseCtx) {
    let mut raw = String::new();
    let mut nor = false;
    let mut lit = false;
    let mut sty: Option<&str> = None;
    let mut scr: Option<&str> = None;
    let mut has_aln = false;
    let mut color_hex: Option<&str> = None;

    for ch in &el.children {
        let OoxmlNode::Element(ce) = ch else {
            continue;
        };
        if ce.namespace == XmlNamespace::Wml && ce.local_name.as_ref() == "rPr" {
            if let Some(c_el) = find_child(ce, "color")
                && let Some(v) = val_attr(c_el)
                && !v.trim().eq_ignore_ascii_case("auto")
            {
                color_hex = Some(v.trim());
            }
            continue;
        }
        match ce.local_name.as_ref() {
            "t" => raw.push_str(&collect_text_of(ce)),
            "rPr" => {
                if find_child(ce, "nor").is_some_and(on_off_attr) {
                    nor = true;
                }
                if find_child(ce, "lit").is_some_and(on_off_attr) {
                    lit = true;
                }
                if find_child(ce, "aln").is_some_and(on_off_attr) {
                    has_aln = true;
                }
                sty = find_child(ce, "sty").and_then(val_attr);
                scr = find_child(ce, "scr").and_then(val_attr);
            }
            _ => {}
        }
    }
    if has_aln {
        ctx.push_str(" & ");
    }
    if raw.is_empty() {
        return;
    }

    let mut body_ctx = ReverseCtx::new();
    emit_styled_run_body(&raw, nor, lit, sty, scr, &mut body_ctx);
    if let Some(hex) = color_hex
        && let Some(color_tok) = color_hex_to_latex(hex)
    {
        ctx.push_str(r"\color");
        ctx.push_wrapped_arg(&color_tok);
        ctx.push_wrapped_arg(&body_ctx.out);
    } else {
        ctx.push_str(&body_ctx.out);
    }
}

fn emit_styled_run_body(
    raw: &str,
    nor: bool,
    lit: bool,
    sty: Option<&str>,
    scr: Option<&str>,
    ctx: &mut ReverseCtx,
) {
    if nor {
        ctx.push_str(r"\text");
        ctx.push_wrapped_arg(&escape_latex_text(raw));
        return;
    }
    if let Some(script_macro) = scr.and_then(|s| match s {
        "double-struck" => Some(r"\mathbb"),
        "script" => Some(r"\mathcal"),
        "sans-serif" => Some(r"\mathsf"),
        "monospace" => Some(r"\mathtt"),
        "fraktur" => Some(r"\mathfrak"),
        _ => None,
    }) {
        let mut inner = ReverseCtx::new();
        emit_math_text_latex(raw, true, &mut inner);
        ctx.push_str(script_macro);
        ctx.push_wrapped_arg(&inner.out);
        return;
    }

    let eff_sty = match sty {
        Some(s) => Some(s),
        None if lit => Some("p"),
        None => None,
    };
    match eff_sty {
        Some("b") => {
            let mut inner = ReverseCtx::new();
            emit_math_text_latex(raw, true, &mut inner);
            ctx.push_str(r"\mathbf");
            ctx.push_wrapped_arg(&inner.out);
        }
        Some("bi") => {
            let mut inner = ReverseCtx::new();
            emit_math_text_latex(raw, true, &mut inner);
            ctx.push_str(r"\mathbf{\mathit{");
            ctx.out.push_str(&inner.out);
            ctx.out.push_str("}}");
        }
        Some("i") => {
            let mut inner = ReverseCtx::new();
            emit_math_text_latex(raw, true, &mut inner);
            ctx.push_str(r"\mathit");
            ctx.push_wrapped_arg(&inner.out);
        }
        Some("p") => {
            if MATH_FUNCTIONS.contains(&raw) {
                ctx.push_str("\\");
                ctx.out.push_str(raw);
            } else {
                let mut inner = ReverseCtx::new();
                emit_math_text_latex(raw, true, &mut inner);
                ctx.push_str(r"\mathrm");
                ctx.push_wrapped_arg(&inner.out);
            }
        }
        _ => emit_math_text_latex(raw, true, ctx),
    }
}

fn emit_math_text_latex(raw: &str, escape_delims: bool, ctx: &mut ReverseCtx) {
    let mut buf = [0u8; 4];
    for ch in raw.chars() {
        let s = ch.encode_utf8(&mut buf);
        if let Some((cmd, _)) = MATH_SYMBOLS.iter().find(|&&(_, sym)| sym == s) {
            ctx.push_str("\\");
            ctx.out.push_str(cmd);
            continue;
        }
        match ch {
            '\u{00A0}' => ctx.push_str(r"\ "),
            '\u{2009}' => ctx.push_str(r"\,"),
            '\u{205F}' => ctx.push_str(r"\:"),
            '\u{2005}' => ctx.push_str(r"\;"),
            '\u{2001}' => ctx.push_str(r"\quad "),
            '{' | '}' | '%' | '$' | '&' | '#' | '_' if escape_delims => {
                ctx.out.push('\\');
                ctx.out.push(ch);
            }
            _ => {
                if ends_with_alpha_macro(&ctx.out) && ch.is_ascii_alphabetic() {
                    ctx.out.push(' ');
                }
                ctx.out.push(ch);
            }
        }
    }
}

fn escape_latex_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '{' | '}' | '%' | '$' | '&' | '#' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn emit_fraction_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
    let f_type = find_child(el, "fPr")
        .and_then(|pr| find_child(pr, "type"))
        .and_then(val_attr)
        .unwrap_or("bar");
    let num = find_child(el, "num")
        .map(|n| emit_sub_to_string(n, depth, ctx))
        .unwrap_or_default();
    let den = find_child(el, "den")
        .map(|d| emit_sub_to_string(d, depth, ctx))
        .unwrap_or_default();
    if f_type == "noBar" {
        ctx.push_str(r"\binom");
    } else {
        ctx.push_str(r"\frac");
    }
    ctx.push_wrapped_arg(&num);
    ctx.push_wrapped_arg(&den);
}

fn emit_radical_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
    let deg_hide = find_child(el, "radPr")
        .and_then(|pr| find_child(pr, "degHide"))
        .is_some_and(on_off_attr);
    let deg = if deg_hide {
        String::new()
    } else {
        find_child(el, "deg")
            .map(|d| emit_sub_to_string(d, depth, ctx))
            .unwrap_or_default()
    };
    let body = find_child(el, "e")
        .map(|e| emit_sub_to_string(e, depth, ctx))
        .unwrap_or_default();
    ctx.push_str(r"\sqrt");
    if !deg.is_empty() {
        ctx.out.push('[');
        ctx.out.push_str(&deg);
        ctx.out.push(']');
    }
    ctx.push_wrapped_arg(&body);
}

fn emit_script_latex(
    el: &OoxmlElement,
    depth: usize,
    ctx: &mut ReverseCtx,
    has_sub: bool,
    has_sup: bool,
) {
    let base = find_child(el, "e")
        .map(|e| emit_sub_to_string(e, depth, ctx))
        .unwrap_or_default();
    if is_bare_script_token(&base) || is_atomic_latex_expr(&base) {
        ctx.push_str(&base);
    } else {
        ctx.push_wrapped_arg(&base);
    }
    if has_sub && let Some(sub_el) = find_child(el, "sub") {
        let s = emit_sub_to_string(sub_el, depth, ctx);
        ctx.push_script('_', &s);
    }
    if has_sup && let Some(sup_el) = find_child(el, "sup") {
        let s = emit_sub_to_string(sup_el, depth, ctx);
        ctx.push_script('^', &s);
    }
}

fn consume_delim_after_macro(rest: &str) -> Option<usize> {
    let ws = rest.len() - rest.trim_start().len();
    let tail = &rest[ws..];
    if let Some(after_slash) = tail.strip_prefix('\\') {
        let cmd_len = after_slash
            .chars()
            .take_while(|c| c.is_ascii_alphabetic())
            .map(char::len_utf8)
            .sum::<usize>();
        let token_len = if cmd_len > 0 {
            cmd_len
        } else {
            after_slash.chars().next()?.len_utf8()
        };
        return Some(ws + 1 + token_len);
    }
    let ch = tail.chars().next()?;
    Some(ws + ch.len_utf8())
}

fn macro_keyword_boundary(rest: &str) -> bool {
    rest.chars()
        .next()
        .is_some_and(|c| !c.is_ascii_alphabetic())
}

fn is_atomic_latex_expr(s: &str) -> bool {
    let trimmed = s.trim();
    if !trimmed.starts_with(r"\left") || !macro_keyword_boundary(&trimmed[5..]) {
        return false;
    }
    let mut pos = 0usize;
    let mut depth = 0usize;
    while pos < trimmed.len() {
        let slice = &trimmed[pos..];
        if !slice.starts_with('\\') {
            let Some(ch) = slice.chars().next() else {
                break;
            };
            pos += ch.len_utf8();
            continue;
        }
        if slice.starts_with(r"\left") && macro_keyword_boundary(&slice[5..]) {
            let Some(adv) = consume_delim_after_macro(&slice[5..]) else {
                return false;
            };
            depth += 1;
            pos += 5 + adv;
        } else if slice.starts_with(r"\right") && macro_keyword_boundary(&slice[6..]) {
            let Some(adv) = consume_delim_after_macro(&slice[6..]) else {
                return false;
            };
            let Some(next_depth) = depth.checked_sub(1) else {
                return false;
            };
            depth = next_depth;
            pos += 6 + adv;
            if depth == 0 {
                return pos == trimmed.len();
            }
        } else {
            let step = consume_delim_after_macro(slice).unwrap_or(1);
            pos += step;
        }
    }
    false
}

fn emit_prescript_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
    ctx.push_str("{}");
    if let Some(sub_el) = find_child(el, "sub") {
        let s = emit_sub_to_string(sub_el, depth, ctx);
        if !s.is_empty() {
            ctx.push_script('_', &s);
        }
    }
    if let Some(sup_el) = find_child(el, "sup") {
        let s = emit_sub_to_string(sup_el, depth, ctx);
        if !s.is_empty() {
            ctx.push_script('^', &s);
        }
    }
    let base = find_child(el, "e")
        .map(|e| emit_sub_to_string(e, depth, ctx))
        .unwrap_or_default();
    if !base.is_empty() {
        ctx.out.push(' ');
        if is_bare_script_token(&base) {
            ctx.push_str(&base);
        } else {
            ctx.push_wrapped_arg(&base);
        }
    }
}

fn emit_nary_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
    let pr = find_child(el, "naryPr");
    let chr = pr
        .and_then(|p| find_child(p, "chr"))
        .and_then(val_attr)
        .unwrap_or("∫");
    let sub_hide = pr
        .and_then(|p| find_child(p, "subHide"))
        .is_some_and(on_off_attr);
    let sup_hide = pr
        .and_then(|p| find_child(p, "supHide"))
        .is_some_and(on_off_attr);

    if let Some((cmd, _, _)) = NARY_OPS.iter().find(|&&(_, sym, _)| sym == chr) {
        ctx.push_str("\\");
        ctx.out.push_str(cmd);
    } else {
        ctx.push_str(chr);
    }
    if !sub_hide && let Some(sub_el) = find_child(el, "sub") {
        let s = emit_sub_to_string(sub_el, depth, ctx);
        if !s.is_empty() {
            ctx.push_script('_', &s);
        }
    }
    if !sup_hide && let Some(sup_el) = find_child(el, "sup") {
        let s = emit_sub_to_string(sup_el, depth, ctx);
        if !s.is_empty() {
            ctx.push_script('^', &s);
        }
    }
    if let Some(e_el) = find_child(el, "e") {
        let body = emit_sub_to_string(e_el, depth, ctx);
        if !body.is_empty() {
            ctx.out.push(' ');
            ctx.out.push_str(&body);
        }
    }
}

fn emit_delim_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
    let pr = find_child(el, "dPr");
    let beg = pr
        .and_then(|p| find_child(p, "begChr"))
        .and_then(val_attr)
        .unwrap_or("(");
    let end = pr
        .and_then(|p| find_child(p, "endChr"))
        .and_then(val_attr)
        .unwrap_or(")");
    let sep = pr
        .and_then(|p| find_child(p, "sepChr"))
        .and_then(val_attr)
        .unwrap_or("|");
    let grow = pr
        .and_then(|p| find_child(p, "grow"))
        .map(on_off_attr)
        .unwrap_or(true);
    let e_children: Vec<&OoxmlElement> = el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(Arc::as_ref)
        .filter(|e| e.local_name.as_ref() == "e")
        .collect();

    if e_children.len() == 1
        && let Some(inner_elem) = single_non_pr_element(e_children[0])
    {
        if beg == "(" && end == ")" && inner_elem.local_name.as_ref() == "f" {
            let f_type = find_child(inner_elem, "fPr")
                .and_then(|p| find_child(p, "type"))
                .and_then(val_attr);
            if f_type == Some("noBar") {
                emit_fraction_latex(inner_elem, depth + 1, ctx);
                return;
            }
        }
        if beg == "{" && end.is_empty() {
            match inner_elem.local_name.as_ref() {
                "m" => {
                    emit_matrix_latex(inner_elem, "cases", depth + 1, ctx);
                    return;
                }
                "eqArr" => {
                    emit_eq_arr_latex(inner_elem, "cases", depth + 1, ctx);
                    return;
                }
                _ => {}
            }
        }
        if inner_elem.local_name.as_ref() == "m"
            && let Some(env_name) = match (beg, end) {
                ("(", ")") => Some("pmatrix"),
                ("[", "]") => Some("bmatrix"),
                ("{", "}") => Some("Bmatrix"),
                ("|", "|") => Some("vmatrix"),
                ("‖", "‖") => Some("Vmatrix"),
                _ => None,
            }
        {
            emit_matrix_latex(inner_elem, env_name, depth + 1, ctx);
            return;
        }
    }

    if !grow {
        if !beg.is_empty() {
            ctx.push_str(&delim_char_to_latex(beg));
        }
        for (idx, seg) in e_children.iter().enumerate() {
            if idx > 0 && !sep.is_empty() {
                ctx.push_str(&delim_char_to_latex(sep));
            }
            emit_omml_children(seg, depth + 1, ctx);
        }
        if !end.is_empty() {
            ctx.push_str(&delim_char_to_latex(end));
        }
        return;
    }

    ctx.push_str(r"\left");
    ctx.out.push_str(&delim_char_to_latex(beg));
    ctx.out.push(' ');
    for (idx, seg) in e_children.iter().enumerate() {
        if idx > 0 {
            ctx.push_str(r" \middle");
            ctx.out.push_str(&delim_char_to_latex(sep));
            ctx.out.push(' ');
        }
        emit_omml_children(seg, depth + 1, ctx);
    }
    ctx.push_str(r" \right");
    ctx.out.push_str(&delim_char_to_latex(end));
}

fn delim_char_to_latex(delim: &str) -> String {
    match delim {
        "" => ".".to_owned(),
        "{" => r"\{".to_owned(),
        "}" => r"\}".to_owned(),
        "‖" => r"\|".to_owned(),
        "⟨" => r"\langle".to_owned(),
        "⟩" => r"\rangle".to_owned(),
        "⌊" => r"\lfloor".to_owned(),
        "⌋" => r"\rfloor".to_owned(),
        "⌈" => r"\lceil".to_owned(),
        "⌉" => r"\rceil".to_owned(),
        other => other.to_owned(),
    }
}

fn emit_matrix_latex(el: &OoxmlElement, env_name: &str, depth: usize, ctx: &mut ReverseCtx) {
    ctx.push_str(&format!(r"\begin{{{env_name}}} "));
    let mut row_idx = 0usize;
    for ch in &el.children {
        let Some(mr) = ch.as_element() else {
            continue;
        };
        if mr.local_name.as_ref() != "mr" {
            continue;
        }
        if row_idx > 0 {
            ctx.push_str(r" \\ ");
        }
        row_idx += 1;
        let mut cell_idx = 0usize;
        for cell_node in &mr.children {
            let Some(cell) = cell_node.as_element() else {
                continue;
            };
            if cell.local_name.as_ref() != "e" {
                continue;
            }
            if cell_idx > 0 {
                ctx.push_str(" & ");
            }
            cell_idx += 1;
            emit_omml_children(cell, depth + 1, ctx);
        }
    }
    ctx.push_str(&format!(r" \end{{{env_name}}}"));
}

fn emit_eq_arr_latex(el: &OoxmlElement, env_name: &str, depth: usize, ctx: &mut ReverseCtx) {
    ctx.push_str(&format!(r"\begin{{{env_name}}} "));
    let mut row_idx = 0usize;
    for ch in &el.children {
        let Some(e_el) = ch.as_element() else {
            continue;
        };
        if e_el.local_name.as_ref() != "e" {
            continue;
        }
        if row_idx > 0 {
            ctx.push_str(r" \\ ");
        }
        row_idx += 1;
        emit_omml_children(e_el, depth + 1, ctx);
    }
    ctx.push_str(&format!(r" \end{{{env_name}}}"));
}

fn emit_accent_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
    let chr = find_child(el, "accPr")
        .and_then(|p| find_child(p, "chr"))
        .and_then(val_attr)
        .unwrap_or("\u{0302}");
    let cmd = ACCENTS
        .iter()
        .find(|&&(_, c)| c == chr)
        .map(|&(name, _)| name)
        .unwrap_or_else(|| match chr {
            "^" | "\u{02C6}" => "hat",
            "~" | "\u{02DC}" => "tilde",
            "¯" => "bar",
            "→" => "vec",
            "˙" => "dot",
            "¨" => "ddot",
            _ => "hat",
        });
    let body = find_child(el, "e")
        .map(|e| emit_sub_to_string(e, depth, ctx))
        .unwrap_or_default();
    let is_wide = body.chars().count() > 1 && !is_bare_script_token(&body);
    let final_cmd = match cmd {
        "hat" if is_wide => "widehat",
        "tilde" if is_wide => "widetilde",
        other => other,
    };
    ctx.push_str("\\");
    ctx.out.push_str(final_cmd);
    ctx.push_wrapped_arg(&body);
}

fn emit_bar_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
    let is_bot = find_child(el, "barPr")
        .and_then(|p| find_child(p, "pos"))
        .and_then(val_attr)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("bot"));
    let body = find_child(el, "e")
        .map(|e| emit_sub_to_string(e, depth, ctx))
        .unwrap_or_default();
    ctx.push_str(if is_bot { r"\underline" } else { r"\overline" });
    ctx.push_wrapped_arg(&body);
}

fn emit_group_chr_latex(
    el: &OoxmlElement,
    depth: usize,
    ctx: &mut ReverseCtx,
    lim: Option<(&str, bool)>,
) {
    let pr = find_child(el, "groupChrPr");
    let is_top = pr
        .and_then(|p| find_child(p, "pos"))
        .and_then(val_attr)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("top"));
    let chr = pr
        .and_then(|p| find_child(p, "chr"))
        .and_then(val_attr)
        .map(str::trim)
        .unwrap_or("");
    let body = find_child(el, "e")
        .map(|e| emit_sub_to_string(e, depth, ctx))
        .unwrap_or_default();
    let macro_name = match chr {
        "\u{0302}" | "^" | "\u{02C6}" if is_top => r"\widehat",
        "\u{0303}" | "~" | "\u{02DC}" if is_top => r"\widetilde",
        "_" | "\u{203E}" | "-" | "─" | "―" => {
            if is_top {
                r"\overline"
            } else {
                r"\underline"
            }
        }
        _ => {
            if is_top {
                r"\overbrace"
            } else {
                r"\underbrace"
            }
        }
    };
    ctx.push_str(macro_name);
    ctx.push_wrapped_arg(&body);
    if let Some((lim_str, upper)) = lim
        && !lim_str.is_empty()
    {
        ctx.push_script(if upper { '^' } else { '_' }, lim_str);
    }
}

fn emit_lim_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx, upper: bool) {
    let lim_str = find_child(el, "lim")
        .map(|l| emit_sub_to_string(l, depth, ctx))
        .unwrap_or_default();
    if let Some(e_el) = find_child(el, "e") {
        if let Some(inner) = single_non_pr_element(e_el)
            && inner.local_name.as_ref() == "groupChr"
        {
            emit_group_chr_latex(inner, depth + 1, ctx, Some((&lim_str, upper)));
            return;
        }
        emit_omml_children(e_el, depth + 1, ctx);
    }
    if !lim_str.is_empty() {
        ctx.push_script(if upper { '^' } else { '_' }, &lim_str);
    }
}

fn single_non_pr_element(el: &OoxmlElement) -> Option<&OoxmlElement> {
    let mut found = None;
    for ch in &el.children {
        if let OoxmlNode::Element(ce) = ch {
            if is_omml_pr_tag(ce.local_name.as_ref()) {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some(ce.as_ref());
        }
    }
    found
}

const LATEX_NAMED_COLORS: &[(&str, [u8; 3])] = &[
    ("black", [0, 0, 0]),
    ("white", [255, 255, 255]),
    ("red", [255, 0, 0]),
    ("green", [0, 128, 0]),
    ("blue", [0, 0, 255]),
    ("cyan", [0, 255, 255]),
    ("magenta", [255, 0, 255]),
    ("yellow", [255, 255, 0]),
    ("orange", [255, 165, 0]),
    ("purple", [128, 0, 128]),
    ("gray", [128, 128, 128]),
    ("grey", [128, 128, 128]),
    ("brown", [165, 42, 42]),
    ("lime", [0, 255, 0]),
    ("olive", [128, 128, 0]),
    ("teal", [0, 128, 128]),
    ("navy", [0, 0, 128]),
    ("maroon", [128, 0, 0]),
    ("silver", [192, 192, 192]),
];

fn parse_latex_color(spec: &str) -> Option<[u8; 3]> {
    let trimmed = spec.trim();
    if let Some((_, rgb)) = LATEX_NAMED_COLORS
        .iter()
        .find(|&&(name, _)| name.eq_ignore_ascii_case(trimmed))
    {
        return Some(*rgb);
    }
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some([r, g, b])
}

fn color_hex_to_latex(val: &str) -> Option<String> {
    let hex = val.trim().strip_prefix('#').unwrap_or(val.trim());
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    if let Some((name, _)) = LATEX_NAMED_COLORS
        .iter()
        .find(|&&(_, rgb)| rgb == [r, g, b])
    {
        return Some((*name).to_owned());
    }
    Some(format!("#{r:02X}{g:02X}{b:02X}"))
}

fn find_child<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    el.children.iter().find_map(|c| match c {
        OoxmlNode::Element(ce) if ce.local_name.as_ref() == local => Some(ce.as_ref()),
        _ => None,
    })
}

fn val_attr(el: &OoxmlElement) -> Option<&str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == "val")
        .map(|a| a.value.as_ref())
}

fn on_off_attr(el: &OoxmlElement) -> bool {
    match val_attr(el).map(str::trim) {
        None => true,
        Some(v) => {
            v.eq_ignore_ascii_case("1")
                || v.eq_ignore_ascii_case("true")
                || v.eq_ignore_ascii_case("on")
        }
    }
}

fn collect_text_of(el: &OoxmlElement) -> String {
    let mut out = String::new();
    for ch in &el.children {
        if let OoxmlNode::Text(t) = ch {
            out.push_str(&t.value);
        }
    }
    out
}

fn is_omml_pr_tag(local: &str) -> bool {
    matches!(
        local,
        "oMathParaPr"
            | "rPr"
            | "fPr"
            | "sSupPr"
            | "sSubPr"
            | "sSubSupPr"
            | "sPrePr"
            | "radPr"
            | "dPr"
            | "naryPr"
            | "mPr"
            | "accPr"
            | "barPr"
            | "eqArrPr"
            | "funcPr"
            | "limLowPr"
            | "limUppPr"
            | "groupChrPr"
            | "borderBoxPr"
            | "boxPr"
            | "phantPr"
            | "ctrlPr"
    )
}

#[cfg(test)]
mod tests {
    use super::{
        LatexError, MAX_LATEX_DEPTH, MAX_LATEX_LEN, MAX_LATEX_NODES, latex_to_omml, omml_to_latex,
    };
    use crate::namespaces::{PrefixTag, XmlNamespace};
    use crate::tree::{NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlText};
    use rocx_contracts::NodeId;
    use std::sync::Arc;

    #[test]
    fn covers_delimiters_styles_limits_and_edge_cases() {
        let mut alloc = NodeIdAllocator::new();
        let cases = [
            r"\left\langle a \middle| b \right\rangle + \left\lfloor x \right\rfloor + \left\lceil y \right\rceil + \left\| v \right\|",
            r"\overset{*}{X} + \underset{0}{Y} + \boxed{a+b} + \phantom{z}",
            r"\mathsf{S} + \mathtt{T} + \mathfrak{F} + \mathbf{\mathit{B}}",
            r"\sum\limits_{i=1}^n x_i + \int\nolimits_0^1 t\,dt",
            r"\sqrt[]{x} + \{a\} + \% + \$ + \& + \# + \_ + \ ",
            r"\overbrace{x+y} + \underbrace{a+b}",
            r"f'(x) + {a+b}^2 + \left( \frac{1}{2} \right)^3",
            r"{}_a X + {}^b Y",
        ];
        for src in cases {
            let omml = latex_to_omml(src, false, &mut alloc)
                .unwrap_or_else(|e| panic!("failed on `{src}`: {e}"));
            let back = omml_to_latex(&omml);
            assert!(!back.is_empty());
            let reparsed = latex_to_omml(&back, false, &mut alloc)
                .unwrap_or_else(|e| panic!("reparse failed on `{back}`: {e}"));
            assert_eq!(omml_to_latex(&reparsed), back);
        }

        // Verify error cases and Display formatting.
        let errs = [
            "",
            "   ",
            "a\u{0000}b",
            "x^a^b",
            "x_a_b",
            "x^",
            "x_",
            r"\unknownmacro",
            r"\begin{bogus} a \end{bogus}",
            r"\begin{pmatrix} a \end{bmatrix}",
            r"\sqrt[3{x}",
            r"\text{unclosed",
            r"\text{bad\",
            r"\right)",
            r"a & b",
            r"\\",
            r"\left?",
            r"{a",
            r"a}",
            r"\frac{a}",
            r"\overbrace",
        ];
        for bad in errs {
            let err: LatexError = latex_to_omml(bad, false, &mut alloc)
                .expect_err(&format!("expected error for `{bad}`"));
            assert!(!err.to_string().is_empty());
        }

        // Depth boundary: 32 succeeds, 33 fails.
        let ok_deep = format!(
            "{}x{}",
            "{".repeat(MAX_LATEX_DEPTH - 1),
            "}".repeat(MAX_LATEX_DEPTH - 1)
        );
        assert!(latex_to_omml(&ok_deep, false, &mut alloc).is_ok());
        let too_deep = format!(
            "{}x{}",
            "{".repeat(MAX_LATEX_DEPTH + 1),
            "}".repeat(MAX_LATEX_DEPTH + 1)
        );
        assert!(latex_to_omml(&too_deep, false, &mut alloc).is_err());

        // Length boundary: MAX_LATEX_LEN succeeds, +1 fails.
        let ok_len = format!(r"\text{{{}}}", "x".repeat(MAX_LATEX_LEN - 7));
        assert_eq!(ok_len.len(), MAX_LATEX_LEN);
        assert!(latex_to_omml(&ok_len, false, &mut alloc).is_ok());
        let too_len = "x".repeat(MAX_LATEX_LEN + 1);
        assert!(latex_to_omml(&too_len, false, &mut alloc).is_err());

        // Node boundary: MAX_LATEX_NODES + 5 fails.
        let too_nodes = "{a}".repeat(MAX_LATEX_NODES + 5);
        assert!(latex_to_omml(&too_nodes, false, &mut alloc).is_err());
    }

    #[test]
    fn reverse_omml_handles_external_and_deeply_nested_trees() {
        let mk_el = |local: &str, children: Vec<OoxmlNode>| -> Arc<OoxmlElement> {
            Arc::new(OoxmlElement {
                id: NodeId(1),
                kind: NodeKind::Generic,
                prefix_tag: PrefixTag::M,
                namespace: XmlNamespace::Omml,
                local_name: Arc::from(local),
                meta: None,
                attributes: Box::new([]),
                children: children.into_boxed_slice(),
            })
        };
        let mk_t = |txt: &str| -> OoxmlNode {
            let leaf = OoxmlNode::Text(Arc::new(OoxmlText {
                id: NodeId(2),
                value: txt.into(),
            }));
            OoxmlNode::Element(mk_el("r", vec![OoxmlNode::Element(mk_el("t", vec![leaf]))]))
        };

        // Multi-line oMathPara + func + deep recursion guard.
        let m1 = OoxmlNode::Element(mk_el("oMath", vec![mk_t("x=1")]));
        let m2 = OoxmlNode::Element(mk_el("oMath", vec![mk_t("y=2")]));
        let para = mk_el("oMathPara", vec![m1, m2]);
        assert_eq!(
            omml_to_latex(&para),
            r"\begin{aligned} x=1 \\ y=2 \end{aligned}"
        );

        let func = mk_el(
            "oMath",
            vec![OoxmlNode::Element(mk_el(
                "func",
                vec![
                    OoxmlNode::Element(mk_el("fName", vec![mk_t("sin")])),
                    OoxmlNode::Element(mk_el("e", vec![mk_t("t")])),
                ],
            ))],
        );
        assert_eq!(omml_to_latex(&func), "sin t");

        let mut deep = mk_t("leaf");
        for _ in 0..80 {
            deep = OoxmlNode::Element(mk_el("box", vec![deep]));
        }
        let deep_root = mk_el("oMath", vec![deep]);
        let _ = omml_to_latex(&deep_root);
    }

    fn contains_char_in_debug(el: &OoxmlElement, needle: &str) -> bool {
        format!("{el:?}").contains(needle)
    }

    #[test]
    fn fix_round_1_escaped_delimiters_and_nary_depth_regressions() {
        let mut alloc = NodeIdAllocator::new();

        // Fix 1: \| must produce double-bar ‖ distinct from single-bar |.
        let norm = latex_to_omml(r"\left\| v \right\|", false, &mut alloc).expect("norm");
        assert!(contains_char_in_debug(&norm, "‖"));
        assert_eq!(omml_to_latex(&norm), r"\left\| v \right\|");

        let abs_val = latex_to_omml(r"\left| v \right|", false, &mut alloc).expect("abs");
        assert!(!contains_char_in_debug(&abs_val, "‖"));
        assert_eq!(omml_to_latex(&abs_val), r"\left| v \right|");

        let vert_mid = latex_to_omml(r"\left\Vert a \middle\| b \right\Vert", false, &mut alloc)
            .expect("vert middle");
        assert!(contains_char_in_debug(&vert_mid, "‖"));
        let vert_round = omml_to_latex(&vert_mid);
        assert_eq!(vert_round, r"\left\| a \middle\| b \right\|");
        let vert_reparsed = latex_to_omml(&vert_round, false, &mut alloc).expect("reparse vert");
        assert_eq!(omml_to_latex(&vert_reparsed), vert_round);

        // Unescaped { after \left must still be rejected; escaped \{ must work.
        assert!(latex_to_omml(r"\left{ x \right}", false, &mut alloc).is_err());
        let braces = latex_to_omml(r"\left\{ x \right\}", false, &mut alloc).expect("braces");
        assert_eq!(omml_to_latex(&braces), r"\left\{ x \right\}");

        // Fix 2: repeated \int tokens must obey MAX_LATEX_DEPTH even under LEN/NODES limits.
        let deep_nary = r"\int ".repeat(100);
        assert!(deep_nary.len() <= MAX_LATEX_LEN);
        assert!(latex_to_omml(&deep_nary, false, &mut alloc).is_err());

        let huge_nary = r"\int ".repeat(800);
        assert!(huge_nary.len() <= MAX_LATEX_LEN);
        assert!(latex_to_omml(&huge_nary, false, &mut alloc).is_err());

        let over_depth_nary = r"\int ".repeat(MAX_LATEX_DEPTH + 2);
        assert!(latex_to_omml(&over_depth_nary, false, &mut alloc).is_err());

        let seq_nary = latex_to_omml(r"\int_0^1 x\,dx + \int_0^1 y\,dy", false, &mut alloc)
            .expect("sequential integrals");
        assert!(omml_to_latex(&seq_nary).contains(r"\int"));
    }

    #[test]
    fn fix_round_1_delimiter_precedence_and_styled_escaping_regressions() {
        let mut alloc = NodeIdAllocator::new();

        // Fix 3: \left...\right followed by trailing tokens must keep outer braces in script base.
        let base_plus = latex_to_omml(r"{\left(a\right)+1}^2", false, &mut alloc).expect("base+1");
        let emitted_plus = omml_to_latex(&base_plus);
        assert_eq!(emitted_plus, r"{\left( a \right)+1}^2");
        let reparsed_plus =
            latex_to_omml(&emitted_plus, false, &mut alloc).expect("reparse base+1");
        assert_eq!(omml_to_latex(&reparsed_plus), emitted_plus);

        let unbraced_plus =
            latex_to_omml(r"\left(a\right)+1^2", false, &mut alloc).expect("unbraced");
        assert_ne!(omml_to_latex(&unbraced_plus), emitted_plus);

        let two_delims = latex_to_omml(r"{\left(a\right)\left(b\right)}^2", false, &mut alloc)
            .expect("two delims");
        assert_eq!(
            omml_to_latex(&two_delims),
            r"{\left( a \right)\left( b \right)}^2"
        );

        let atomic_delim =
            latex_to_omml(r"\left(a\right)^2", false, &mut alloc).expect("atomic delim");
        assert_eq!(omml_to_latex(&atomic_delim), r"\left( a \right)^2");

        let nested_delim = latex_to_omml(r"\left(\left[a\right]\right)^2", false, &mut alloc)
            .expect("nested delim");
        assert_eq!(
            omml_to_latex(&nested_delim),
            r"\left( \left[ a \right] \right)^2"
        );

        // Fix 4: styled runs must escape LaTeX delimiter/special chars on reverse emission.
        let styled_cases = [
            (r"\mathbf{a\_b}", r"\_"),
            (r"\mathbb{C\&D}", r"\&"),
            (r"\mathcal{A\%B}", r"\%"),
            (r"\mathsf{x\$y}", r"\$"),
            (r"\mathtt{u\#v}", r"\#"),
            (r"\mathfrak{p\{q\}}", r"\{"),
            (r"\mathrm{r\_s}", r"\_"),
            (r"\mathit{m\&n}", r"\&"),
        ];
        for (src, expected_escape) in styled_cases {
            let omml = latex_to_omml(src, false, &mut alloc).expect("styled input");
            let emitted = omml_to_latex(&omml);
            assert!(
                emitted.contains(expected_escape),
                "expected {expected_escape} in {emitted} from {src}"
            );
            let reparsed = latex_to_omml(&emitted, false, &mut alloc).expect("reparse styled");
            assert_eq!(omml_to_latex(&reparsed), emitted);
        }
    }

    #[test]
    fn round_trips_bold_italic_sty_bi_without_dropping_bold() {
        use super::{omml_node, omml_val_child};

        let mut alloc = NodeIdAllocator::new();
        for src in [
            r"\mathbf{\mathit{B}}",
            r"\mathit{\mathbf{B}}",
            r"\boldsymbol{\mathit{xy}}",
        ] {
            let omml = latex_to_omml(src, false, &mut alloc).expect("parse bold-italic");
            let xml = crate::serialize_ooxml_element(&omml).expect("xml");
            assert!(
                xml.contains(r#"m:val="bi""#),
                "expected m:sty m:val=\"bi\" for `{src}`, got: {xml}"
            );
            let latex = omml_to_latex(&omml);
            assert!(
                latex.contains(r"\mathbf{\mathit{"),
                "expected \\mathbf{{\\mathit{{...}}}} for `{src}`, got: {latex}"
            );
            let reparsed = latex_to_omml(&latex, false, &mut alloc).expect("reparse bi");
            let xml2 = crate::serialize_ooxml_element(&reparsed).expect("xml2");
            assert!(
                xml2.contains(r#"m:val="bi""#),
                "round-trip dropped m:sty m:val=\"bi\": {xml2}"
            );
            assert_eq!(omml_to_latex(&reparsed), latex);
        }

        // Direct OMML <m:sty m:val="bi"/> -> LaTeX -> OMML preserves bold-italic.
        let raw_omml = omml_node(
            "oMath",
            Vec::new(),
            vec![omml_node(
                "r",
                Vec::new(),
                vec![
                    omml_node(
                        "rPr",
                        Vec::new(),
                        vec![omml_val_child("sty", "bi", &mut alloc)],
                        &mut alloc,
                    ),
                    omml_node(
                        "t",
                        Vec::new(),
                        vec![OoxmlNode::Text(Arc::new(OoxmlText {
                            id: alloc.alloc(),
                            value: "z".into(),
                        }))],
                        &mut alloc,
                    ),
                ],
                &mut alloc,
            )],
            &mut alloc,
        );
        let OoxmlNode::Element(raw_el) = raw_omml else {
            panic!("expected element");
        };
        let emitted = omml_to_latex(&raw_el);
        assert_eq!(emitted, r"\mathbf{\mathit{z}}");
        let reparsed = latex_to_omml(&emitted, false, &mut alloc).expect("reparse raw bi");
        let xml_back = crate::serialize_ooxml_element(&reparsed).expect("xml_back");
        assert!(xml_back.contains(r#"m:val="bi""#), "got: {xml_back}");
    }

    #[test]
    fn task_4_3_bidirectional_latex_omml_parity_and_bounds() {
        use super::{omml_node, omml_val_child};

        let mut alloc = NodeIdAllocator::new();
        let round_trip_cases = [
            (r"\begin{cases} x^2 & x \geq 0 \\ -x & x < 0 \end{cases}", true),
            (r"\begin{aligned} a &= 1 \\ b + c &= 2 \end{aligned}", true),
            (r"\begin{align*} x &= y + 1 \\ z &= 0 \end{align*}", true),
            (r"\begin{eqnarray} f(x) &= x^2 \\ g(x) &= 2x \end{eqnarray}", true),
            (r"\phantom{x} + \hphantom{xy} + \vphantom{z} + \smash{w}", false),
            (
                r"\boxed{a+b} + \cancel{x} + \bcancel{y} + \xcancel{z} + \sout{w}",
                false,
            ),
            (
                r"\color{red}{a+b} + \textcolor{#123456}{c} + {\color{blue} d}",
                false,
            ),
            (
                r"\hat{x} + \tilde{y} + \bar{z} + \vec{v} + \dot{q} + \ddot{q} + \overline{ab} + \underline{cd} + \widehat{abc} + \widetilde{xyz}",
                false,
            ),
            (
                r"\left[ \frac{a}{b} \right] + \left\{ x + 1 \right. + \begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix} + \begin{bmatrix} a \\ b \end{bmatrix} + \begin{Bmatrix} c \end{Bmatrix} + \begin{vmatrix} d \end{vmatrix} + \begin{Vmatrix} e \end{Vmatrix} + \begin{matrix} 1 & 0 \\ 0 & 1 \end{matrix}",
                false,
            ),
            (
                r"\left[ \begin{matrix} 1 & 2 \\ 3 & 4 \end{matrix} \right)",
                false,
            ),
        ];

        for (src, display) in round_trip_cases {
            let omml = latex_to_omml(src, display, &mut alloc)
                .unwrap_or_else(|e| panic!("failed on `{src}`: {e}"));
            let back = omml_to_latex(&omml);
            assert!(!back.is_empty(), "empty reverse output for `{src}`");
            let reparsed = latex_to_omml(&back, display, &mut alloc)
                .unwrap_or_else(|e| panic!("reparse failed on `{back}` (from `{src}`): {e}"));
            assert_eq!(
                omml_to_latex(&reparsed),
                back,
                "round-trip mismatch for `{src}`"
            );
        }

        // Verify exact OMML XML tags for key Task 4.3 constructs.
        let phant_xml = crate::serialize_ooxml_element(
            &latex_to_omml(r"\hphantom{x} + \vphantom{y} + \smash{z}", false, &mut alloc).unwrap(),
        )
        .unwrap();
        assert!(phant_xml.contains("m:zeroAsc"));
        assert!(phant_xml.contains("m:zeroDesc"));
        assert!(phant_xml.contains("m:zeroWid"));
        assert!(phant_xml.contains("m:show"));

        let cancel_xml = crate::serialize_ooxml_element(
            &latex_to_omml(r"\xcancel{x} + \sout{y}", false, &mut alloc).unwrap(),
        )
        .unwrap();
        assert!(cancel_xml.contains("m:strikeBLTR"));
        assert!(cancel_xml.contains("m:strikeTLBR"));
        assert!(cancel_xml.contains("m:strikeH"));
        assert!(cancel_xml.contains("m:hideTop"));

        let color_xml = crate::serialize_ooxml_element(
            &latex_to_omml(r"\color{red}{x}", false, &mut alloc).unwrap(),
        )
        .unwrap();
        assert!(color_xml.contains(r#"w:val="FF0000""#));

        // m:dPr/m:grow="0" emits non-stretching delimiters without \left/\right.
        let fixed_delim = omml_node(
            "oMath",
            Vec::new(),
            vec![omml_node(
                "d",
                Vec::new(),
                vec![
                    omml_node(
                        "dPr",
                        Vec::new(),
                        vec![
                            omml_val_child("begChr", "[", &mut alloc),
                            omml_val_child("endChr", "]", &mut alloc),
                            omml_val_child("grow", "0", &mut alloc),
                        ],
                        &mut alloc,
                    ),
                    omml_node(
                        "e",
                        Vec::new(),
                        vec![omml_node(
                            "r",
                            Vec::new(),
                            vec![omml_node(
                                "t",
                                Vec::new(),
                                vec![OoxmlNode::Text(Arc::new(OoxmlText {
                                    id: alloc.alloc(),
                                    value: "x".into(),
                                }))],
                                &mut alloc,
                            )],
                            &mut alloc,
                        )],
                        &mut alloc,
                    ),
                ],
                &mut alloc,
            )],
            &mut alloc,
        );
        let OoxmlNode::Element(fixed_el) = fixed_delim else {
            panic!("expected element");
        };
        assert_eq!(omml_to_latex(&fixed_el), "[x]");

        // Color error & boundary checks.
        assert!(latex_to_omml(r"\color{notacolor}{x}", false, &mut alloc).is_err());
        let over_depth = format!(
            "{}x{}",
            r"\boxed{".repeat(MAX_LATEX_DEPTH + 1),
            "}".repeat(MAX_LATEX_DEPTH + 1)
        );
        assert!(latex_to_omml(&over_depth, false, &mut alloc).is_err());
        let over_nodes = r"\cancel{a}".repeat(MAX_LATEX_NODES);
        assert!(latex_to_omml(&over_nodes, false, &mut alloc).is_err());
    }
}
