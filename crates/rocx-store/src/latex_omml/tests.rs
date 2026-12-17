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
    let reparsed_plus = latex_to_omml(&emitted_plus, false, &mut alloc).expect("reparse base+1");
    assert_eq!(omml_to_latex(&reparsed_plus), emitted_plus);

    let unbraced_plus = latex_to_omml(r"\left(a\right)+1^2", false, &mut alloc).expect("unbraced");
    assert_ne!(omml_to_latex(&unbraced_plus), emitted_plus);

    let two_delims =
        latex_to_omml(r"{\left(a\right)\left(b\right)}^2", false, &mut alloc).expect("two delims");
    assert_eq!(
        omml_to_latex(&two_delims),
        r"{\left( a \right)\left( b \right)}^2"
    );

    let atomic_delim = latex_to_omml(r"\left(a\right)^2", false, &mut alloc).expect("atomic delim");
    assert_eq!(omml_to_latex(&atomic_delim), r"\left( a \right)^2");

    let nested_delim =
        latex_to_omml(r"\left(\left[a\right]\right)^2", false, &mut alloc).expect("nested delim");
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
        (
            r"\begin{cases} x^2 & x \geq 0 \\ -x & x < 0 \end{cases}",
            true,
        ),
        (r"\begin{aligned} a &= 1 \\ b + c &= 2 \end{aligned}", true),
        (r"\begin{align*} x &= y + 1 \\ z &= 0 \end{align*}", true),
        (
            r"\begin{eqnarray} f(x) &= x^2 \\ g(x) &= 2x \end{eqnarray}",
            true,
        ),
        (
            r"\phantom{x} + \hphantom{xy} + \vphantom{z} + \smash{w}",
            false,
        ),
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
        &latex_to_omml(
            r"\hphantom{x} + \vphantom{y} + \smash{z}",
            false,
            &mut alloc,
        )
        .unwrap(),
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
