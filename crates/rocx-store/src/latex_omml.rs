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

mod structured_command;

mod omml;
use self::omml::{
    ends_with_alpha_macro, err_at, is_bare_script_token, lookup_symbol_unicode,
    wrap_matrix_delimiter,
};
pub use self::omml::{latex_to_omml, linear_text_to_omml, omml_to_latex};
#[cfg(test)]
use self::omml::{omml_node, omml_val_child};

mod latex;
use self::latex::{emit_omml_children, emit_omml_node, parse_latex_color};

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

#[cfg(test)]
mod tests;
