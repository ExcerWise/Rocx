use super::{EquationStructureCategory, EquationTemplateItem};

impl EquationStructureCategory {
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Fractions => "dialogs.equation.fractionsCat",
            Self::Scripts => "dialogs.equation.scriptsCat",
            Self::Radicals => "dialogs.equation.radicalsCat",
            Self::Integrals => "dialogs.equation.integralsCat",
            Self::LargeOperators => "dialogs.equation.largeOpsCat",
            Self::Brackets => "dialogs.equation.bracketsCat",
            Self::Functions => "dialogs.equation.functionsCat",
            Self::Accents => "dialogs.equation.accentCat",
            Self::MatricesCases => "dialogs.equation.matricesCat",
        }
    }

    #[must_use]
    pub const fn templates(self) -> &'static [EquationTemplateItem] {
        match self {
            Self::Fractions => &[
                EquationTemplateItem {
                    id_suffix: "frac",
                    display_label: "a/b",
                    latex: r"\frac{a}{b}",
                },
                EquationTemplateItem {
                    id_suffix: "dfrac",
                    display_label: "A/B",
                    latex: r"\dfrac{a}{b}",
                },
                EquationTemplateItem {
                    id_suffix: "tfrac",
                    display_label: "ᵃ⁄ᵦ",
                    latex: r"\tfrac{a}{b}",
                },
                EquationTemplateItem {
                    id_suffix: "binom",
                    display_label: "(n k)",
                    latex: r"\binom{n}{k}",
                },
                EquationTemplateItem {
                    id_suffix: "deriv",
                    display_label: "dy/dx",
                    latex: r"\frac{dy}{dx}",
                },
                EquationTemplateItem {
                    id_suffix: "pderiv",
                    display_label: "∂f/∂x",
                    latex: r"\frac{\partial f}{\partial x}",
                },
            ],
            Self::Scripts => &[
                EquationTemplateItem {
                    id_suffix: "sup",
                    display_label: "xⁿ",
                    latex: r"x^{n}",
                },
                EquationTemplateItem {
                    id_suffix: "sub",
                    display_label: "xᵢ",
                    latex: r"x_{i}",
                },
                EquationTemplateItem {
                    id_suffix: "subsup",
                    display_label: "xᵢⁿ",
                    latex: r"x_{i}^{2}",
                },
                EquationTemplateItem {
                    id_suffix: "prescript",
                    display_label: "ₐᵇX",
                    latex: r"{}_{a}^{b}X",
                },
                EquationTemplateItem {
                    id_suffix: "exp",
                    display_label: "eⁱπ",
                    latex: r"e^{i\pi}",
                },
                EquationTemplateItem {
                    id_suffix: "pow",
                    display_label: "(a+b)ⁿ",
                    latex: r"(a+b)^{n}",
                },
            ],
            Self::Radicals => &[
                EquationTemplateItem {
                    id_suffix: "sqrt",
                    display_label: "√x",
                    latex: r"\sqrt{x}",
                },
                EquationTemplateItem {
                    id_suffix: "nthroot",
                    display_label: "ⁿ√x",
                    latex: r"\sqrt[n]{x}",
                },
                EquationTemplateItem {
                    id_suffix: "cuberoot",
                    display_label: "³√x",
                    latex: r"\sqrt[3]{x}",
                },
                EquationTemplateItem {
                    id_suffix: "quad",
                    display_label: "−b±√Δ",
                    latex: r"\frac{-b \pm \sqrt{b^{2} - 4ac}}{2a}",
                },
                EquationTemplateItem {
                    id_suffix: "pyth",
                    display_label: "√(a²+b²)",
                    latex: r"\sqrt{a^{2} + b^{2}}",
                },
            ],
            Self::Integrals => &[
                EquationTemplateItem {
                    id_suffix: "int",
                    display_label: "∫ f(x)dx",
                    latex: r"\int f(x)\,dx",
                },
                EquationTemplateItem {
                    id_suffix: "defint",
                    display_label: "∫ₐᵇ f(x)dx",
                    latex: r"\int_{a}^{b} f(x)\,dx",
                },
                EquationTemplateItem {
                    id_suffix: "iint",
                    display_label: "∬ f dA",
                    latex: r"\iint_{D} f(x,y)\,dA",
                },
                EquationTemplateItem {
                    id_suffix: "iiint",
                    display_label: "∭ f dV",
                    latex: r"\iiint_{V} f\,dV",
                },
                EquationTemplateItem {
                    id_suffix: "oint",
                    display_label: "∮ F·dr",
                    latex: r"\oint_{C} \mathbf{F}\cdot d\mathbf{r}",
                },
            ],
            Self::LargeOperators => &[
                EquationTemplateItem {
                    id_suffix: "sum",
                    display_label: "∑ aᵢ",
                    latex: r"\sum_{i=1}^{n} a_{i}",
                },
                EquationTemplateItem {
                    id_suffix: "suminf",
                    display_label: "∑₀^∞ xⁿ",
                    latex: r"\sum_{n=0}^{\infty} x^{n}",
                },
                EquationTemplateItem {
                    id_suffix: "prod",
                    display_label: "∏ xᵢ",
                    latex: r"\prod_{i=1}^{n} x_{i}",
                },
                EquationTemplateItem {
                    id_suffix: "coprod",
                    display_label: "∐ Aᵢ",
                    latex: r"\coprod_{i \in I} A_{i}",
                },
                EquationTemplateItem {
                    id_suffix: "bigcup",
                    display_label: "⋃ Aᵢ",
                    latex: r"\bigcup_{i=1}^{n} A_{i}",
                },
                EquationTemplateItem {
                    id_suffix: "bigcap",
                    display_label: "⋂ Aᵢ",
                    latex: r"\bigcap_{i=1}^{n} A_{i}",
                },
            ],
            Self::Brackets => &[
                EquationTemplateItem {
                    id_suffix: "paren",
                    display_label: "( x )",
                    latex: r"\left( x \right)",
                },
                EquationTemplateItem {
                    id_suffix: "sq",
                    display_label: "[ x ]",
                    latex: r"\left[ x \right]",
                },
                EquationTemplateItem {
                    id_suffix: "brace",
                    display_label: "{ x }",
                    latex: r"\left\{ x \right\}",
                },
                EquationTemplateItem {
                    id_suffix: "abs",
                    display_label: "| x |",
                    latex: r"\left| x \right|",
                },
                EquationTemplateItem {
                    id_suffix: "norm",
                    display_label: "‖ x ‖",
                    latex: r"\left\| x \right\|",
                },
                EquationTemplateItem {
                    id_suffix: "angle",
                    display_label: "⟨x, y⟩",
                    latex: r"\left\langle x, y \right\rangle",
                },
                EquationTemplateItem {
                    id_suffix: "floor",
                    display_label: "⌊ x ⌋",
                    latex: r"\left\lfloor x \right\rfloor",
                },
                EquationTemplateItem {
                    id_suffix: "ceil",
                    display_label: "⌈ x ⌉",
                    latex: r"\left\lceil x \right\rceil",
                },
            ],
            Self::Functions => &[
                EquationTemplateItem {
                    id_suffix: "sin",
                    display_label: "sin(x)",
                    latex: r"\sin(x)",
                },
                EquationTemplateItem {
                    id_suffix: "cos",
                    display_label: "cos(x)",
                    latex: r"\cos(x)",
                },
                EquationTemplateItem {
                    id_suffix: "tan",
                    display_label: "tan(x)",
                    latex: r"\tan(x)",
                },
                EquationTemplateItem {
                    id_suffix: "ln",
                    display_label: "ln(x)",
                    latex: r"\ln(x)",
                },
                EquationTemplateItem {
                    id_suffix: "log",
                    display_label: "log_b(x)",
                    latex: r"\log_{b}(x)",
                },
                EquationTemplateItem {
                    id_suffix: "lim",
                    display_label: "lim f(x)",
                    latex: r"\lim_{x \to \infty} f(x)",
                },
                EquationTemplateItem {
                    id_suffix: "max",
                    display_label: "max f(x)",
                    latex: r"\max_{x \in S} f(x)",
                },
                EquationTemplateItem {
                    id_suffix: "det",
                    display_label: "det(A)",
                    latex: r"\det(A)",
                },
            ],
            Self::Accents => &[
                EquationTemplateItem {
                    id_suffix: "hat",
                    display_label: "x̂",
                    latex: r"\hat{x}",
                },
                EquationTemplateItem {
                    id_suffix: "bar",
                    display_label: "x̄",
                    latex: r"\bar{x}",
                },
                EquationTemplateItem {
                    id_suffix: "vec",
                    display_label: "v⃗",
                    latex: r"\vec{v}",
                },
                EquationTemplateItem {
                    id_suffix: "tilde",
                    display_label: "x̃",
                    latex: r"\tilde{x}",
                },
                EquationTemplateItem {
                    id_suffix: "dot",
                    display_label: "ẋ",
                    latex: r"\dot{x}",
                },
                EquationTemplateItem {
                    id_suffix: "ddot",
                    display_label: "ẍ",
                    latex: r"\ddot{x}",
                },
                EquationTemplateItem {
                    id_suffix: "overline",
                    display_label: "‾AB",
                    latex: r"\overline{AB}",
                },
                EquationTemplateItem {
                    id_suffix: "overbrace",
                    display_label: "⏞a+b",
                    latex: r"\overbrace{a+b}^{n}",
                },
            ],
            Self::MatricesCases => &[
                EquationTemplateItem {
                    id_suffix: "pmatrix",
                    display_label: "(a b; c d)",
                    latex: r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}",
                },
                EquationTemplateItem {
                    id_suffix: "bmatrix",
                    display_label: "[a b; c d]",
                    latex: r"\begin{bmatrix} a & b \\ c & d \end{bmatrix}",
                },
                EquationTemplateItem {
                    id_suffix: "vmatrix",
                    display_label: "|a b; c d|",
                    latex: r"\begin{vmatrix} a & b \\ c & d \end{vmatrix}",
                },
                EquationTemplateItem {
                    id_suffix: "matrix3",
                    display_label: "(I₃)",
                    latex: r"\begin{pmatrix} 1 & 0 & 0 \\ 0 & 1 & 0 \\ 0 & 0 & 1 \end{pmatrix}",
                },
                EquationTemplateItem {
                    id_suffix: "cases",
                    display_label: "{x² | x≥0",
                    latex: r"\begin{cases} x^{2} & x \geq 0 \\ -x & x < 0 \end{cases}",
                },
                EquationTemplateItem {
                    id_suffix: "aligned",
                    display_label: "a+b = c",
                    latex: r"\begin{aligned} a + b &= c \\ x - y &= z \end{aligned}",
                },
            ],
        }
    }
}
