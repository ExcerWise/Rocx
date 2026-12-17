use super::{EquationSymbolCategory, EquationSymbolItem};

impl EquationSymbolCategory {
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::BasicMath => "dialogs.equation.basicMathCat",
            Self::Greek => "dialogs.equation.greekCat",
            Self::OperatorsRelations => "dialogs.equation.operatorsCat",
            Self::Arrows => "dialogs.equation.arrowsCat",
            Self::SetsLogic => "dialogs.equation.setsLogicCat",
        }
    }

    #[must_use]
    pub const fn items(self) -> &'static [EquationSymbolItem] {
        match self {
            Self::BasicMath => &[
                EquationSymbolItem {
                    glyph: "±",
                    latex: r"\pm",
                },
                EquationSymbolItem {
                    glyph: "∓",
                    latex: r"\mp",
                },
                EquationSymbolItem {
                    glyph: "×",
                    latex: r"\times",
                },
                EquationSymbolItem {
                    glyph: "÷",
                    latex: r"\div",
                },
                EquationSymbolItem {
                    glyph: "⋅",
                    latex: r"\cdot",
                },
                EquationSymbolItem {
                    glyph: "∞",
                    latex: r"\infty",
                },
                EquationSymbolItem {
                    glyph: "∂",
                    latex: r"\partial",
                },
                EquationSymbolItem {
                    glyph: "∇",
                    latex: r"\nabla",
                },
                EquationSymbolItem {
                    glyph: "°",
                    latex: r"\degree",
                },
                EquationSymbolItem {
                    glyph: "′",
                    latex: r"\prime",
                },
                EquationSymbolItem {
                    glyph: "…",
                    latex: r"\ldots",
                },
                EquationSymbolItem {
                    glyph: "⋯",
                    latex: r"\cdots",
                },
            ],
            Self::Greek => &[
                EquationSymbolItem {
                    glyph: "α",
                    latex: r"\alpha",
                },
                EquationSymbolItem {
                    glyph: "β",
                    latex: r"\beta",
                },
                EquationSymbolItem {
                    glyph: "γ",
                    latex: r"\gamma",
                },
                EquationSymbolItem {
                    glyph: "δ",
                    latex: r"\delta",
                },
                EquationSymbolItem {
                    glyph: "ε",
                    latex: r"\varepsilon",
                },
                EquationSymbolItem {
                    glyph: "ζ",
                    latex: r"\zeta",
                },
                EquationSymbolItem {
                    glyph: "η",
                    latex: r"\eta",
                },
                EquationSymbolItem {
                    glyph: "θ",
                    latex: r"\theta",
                },
                EquationSymbolItem {
                    glyph: "λ",
                    latex: r"\lambda",
                },
                EquationSymbolItem {
                    glyph: "μ",
                    latex: r"\mu",
                },
                EquationSymbolItem {
                    glyph: "π",
                    latex: r"\pi",
                },
                EquationSymbolItem {
                    glyph: "ρ",
                    latex: r"\rho",
                },
                EquationSymbolItem {
                    glyph: "σ",
                    latex: r"\sigma",
                },
                EquationSymbolItem {
                    glyph: "τ",
                    latex: r"\tau",
                },
                EquationSymbolItem {
                    glyph: "φ",
                    latex: r"\varphi",
                },
                EquationSymbolItem {
                    glyph: "ψ",
                    latex: r"\psi",
                },
                EquationSymbolItem {
                    glyph: "ω",
                    latex: r"\omega",
                },
                EquationSymbolItem {
                    glyph: "Γ",
                    latex: r"\Gamma",
                },
                EquationSymbolItem {
                    glyph: "Δ",
                    latex: r"\Delta",
                },
                EquationSymbolItem {
                    glyph: "Θ",
                    latex: r"\Theta",
                },
                EquationSymbolItem {
                    glyph: "Λ",
                    latex: r"\Lambda",
                },
                EquationSymbolItem {
                    glyph: "Σ",
                    latex: r"\Sigma",
                },
                EquationSymbolItem {
                    glyph: "Φ",
                    latex: r"\Phi",
                },
                EquationSymbolItem {
                    glyph: "Ψ",
                    latex: r"\Psi",
                },
                EquationSymbolItem {
                    glyph: "Ω",
                    latex: r"\Omega",
                },
            ],
            Self::OperatorsRelations => &[
                EquationSymbolItem {
                    glyph: "≤",
                    latex: r"\leq",
                },
                EquationSymbolItem {
                    glyph: "≥",
                    latex: r"\geq",
                },
                EquationSymbolItem {
                    glyph: "≠",
                    latex: r"\neq",
                },
                EquationSymbolItem {
                    glyph: "≈",
                    latex: r"\approx",
                },
                EquationSymbolItem {
                    glyph: "≡",
                    latex: r"\equiv",
                },
                EquationSymbolItem {
                    glyph: "≅",
                    latex: r"\cong",
                },
                EquationSymbolItem {
                    glyph: "∼",
                    latex: r"\sim",
                },
                EquationSymbolItem {
                    glyph: "∝",
                    latex: r"\propto",
                },
                EquationSymbolItem {
                    glyph: "≪",
                    latex: r"\ll",
                },
                EquationSymbolItem {
                    glyph: "≫",
                    latex: r"\gg",
                },
                EquationSymbolItem {
                    glyph: "⊕",
                    latex: r"\oplus",
                },
                EquationSymbolItem {
                    glyph: "⊗",
                    latex: r"\otimes",
                },
                EquationSymbolItem {
                    glyph: "⊥",
                    latex: r"\perp",
                },
                EquationSymbolItem {
                    glyph: "∥",
                    latex: r"\parallel",
                },
                EquationSymbolItem {
                    glyph: "≜",
                    latex: r"\triangleq",
                },
            ],
            Self::Arrows => &[
                EquationSymbolItem {
                    glyph: "→",
                    latex: r"\to",
                },
                EquationSymbolItem {
                    glyph: "←",
                    latex: r"\gets",
                },
                EquationSymbolItem {
                    glyph: "↔",
                    latex: r"\leftrightarrow",
                },
                EquationSymbolItem {
                    glyph: "↑",
                    latex: r"\uparrow",
                },
                EquationSymbolItem {
                    glyph: "↓",
                    latex: r"\downarrow",
                },
                EquationSymbolItem {
                    glyph: "↦",
                    latex: r"\mapsto",
                },
                EquationSymbolItem {
                    glyph: "⇒",
                    latex: r"\Rightarrow",
                },
                EquationSymbolItem {
                    glyph: "⇐",
                    latex: r"\Leftarrow",
                },
                EquationSymbolItem {
                    glyph: "⇔",
                    latex: r"\Leftrightarrow",
                },
                EquationSymbolItem {
                    glyph: "⟹",
                    latex: r"\Longrightarrow",
                },
                EquationSymbolItem {
                    glyph: "⟺",
                    latex: r"\Longleftrightarrow",
                },
                EquationSymbolItem {
                    glyph: "↗",
                    latex: r"\nearrow",
                },
                EquationSymbolItem {
                    glyph: "↘",
                    latex: r"\searrow",
                },
            ],
            Self::SetsLogic => &[
                EquationSymbolItem {
                    glyph: "∀",
                    latex: r"\forall",
                },
                EquationSymbolItem {
                    glyph: "∃",
                    latex: r"\exists",
                },
                EquationSymbolItem {
                    glyph: "∄",
                    latex: r"\nexists",
                },
                EquationSymbolItem {
                    glyph: "¬",
                    latex: r"\neg",
                },
                EquationSymbolItem {
                    glyph: "∧",
                    latex: r"\wedge",
                },
                EquationSymbolItem {
                    glyph: "∨",
                    latex: r"\vee",
                },
                EquationSymbolItem {
                    glyph: "∈",
                    latex: r"\in",
                },
                EquationSymbolItem {
                    glyph: "∉",
                    latex: r"\notin",
                },
                EquationSymbolItem {
                    glyph: "∋",
                    latex: r"\ni",
                },
                EquationSymbolItem {
                    glyph: "⊂",
                    latex: r"\subset",
                },
                EquationSymbolItem {
                    glyph: "⊆",
                    latex: r"\subseteq",
                },
                EquationSymbolItem {
                    glyph: "⊃",
                    latex: r"\supset",
                },
                EquationSymbolItem {
                    glyph: "⊇",
                    latex: r"\supseteq",
                },
                EquationSymbolItem {
                    glyph: "∪",
                    latex: r"\cup",
                },
                EquationSymbolItem {
                    glyph: "∩",
                    latex: r"\cap",
                },
                EquationSymbolItem {
                    glyph: "∅",
                    latex: r"\emptyset",
                },
                EquationSymbolItem {
                    glyph: "∴",
                    latex: r"\therefore",
                },
                EquationSymbolItem {
                    glyph: "∵",
                    latex: r"\because",
                },
                EquationSymbolItem {
                    glyph: "ℝ",
                    latex: r"\mathbb{R}",
                },
                EquationSymbolItem {
                    glyph: "ℕ",
                    latex: r"\mathbb{N}",
                },
                EquationSymbolItem {
                    glyph: "ℤ",
                    latex: r"\mathbb{Z}",
                },
                EquationSymbolItem {
                    glyph: "ℂ",
                    latex: r"\mathbb{C}",
                },
            ],
        }
    }
}
