use std::sync::Arc;

use rocx_contracts::{NodeId, PartId};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_store::{
    NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlText, PrefixTag, XmlNamespace,
};

use super::{
    OmmlLayoutContext, OmmlParaAlign, is_omml_root, layout_omml_root, shift_math_layout_box,
};
use crate::cascade::ResolvedRunStyle;
use crate::limits::{MAX_MATH_DEPTH, MAX_MATH_NODES};

fn omml_attr(name: &str, value: &str) -> OoxmlAttribute {
    OoxmlAttribute {
        namespace: XmlNamespace::Omml,
        local_name: Arc::from(name),
        prefix: Some(Arc::from("m")),
        value: Box::from(value),
    }
}

fn omml_el(local: &str, attrs: Vec<OoxmlAttribute>, children: Vec<OoxmlNode>) -> OoxmlElement {
    OoxmlElement {
        id: NodeId(1),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::M,
        namespace: XmlNamespace::Omml,
        local_name: Arc::from(local),
        meta: None,
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    }
}

fn omml_node(local: &str, attrs: Vec<OoxmlAttribute>, children: Vec<OoxmlNode>) -> OoxmlNode {
    OoxmlNode::Element(Arc::new(omml_el(local, attrs, children)))
}

fn math_run(text: &str, plain: bool) -> OoxmlNode {
    let t_node = OoxmlNode::Element(Arc::new(omml_el(
        "t",
        Vec::new(),
        vec![OoxmlNode::Text(Arc::new(OoxmlText {
            id: NodeId(2),
            value: Box::from(text),
        }))],
    )));
    let mut children = Vec::new();
    if plain {
        children.push(omml_node(
            "rPr",
            Vec::new(),
            vec![omml_node("sty", vec![omml_attr("val", "p")], Vec::new())],
        ));
    }
    children.push(t_node);
    omml_node("r", Vec::new(), children)
}

fn e_box(children: Vec<OoxmlNode>) -> OoxmlNode {
    omml_node("e", Vec::new(), children)
}

fn test_measurer() -> ShapedTextMeasurer {
    let reg = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    ShapedTextMeasurer::new(reg)
}

#[test]
fn root_detection_and_para_alignment_variants() {
    let m_root = omml_el("oMath", Vec::new(), vec![math_run("x", false)]);
    let para_right = omml_el(
        "oMathPara",
        Vec::new(),
        vec![
            omml_node(
                "oMathParaPr",
                Vec::new(),
                vec![omml_node("jc", vec![omml_attr("val", "right")], Vec::new())],
            ),
            OoxmlNode::Element(Arc::new(m_root.clone())),
        ],
    );
    let non_math = OoxmlElement {
        namespace: XmlNamespace::Wml,
        prefix_tag: PrefixTag::W,
        ..m_root.clone()
    };
    assert!(is_omml_root(&m_root));
    assert!(is_omml_root(&para_right));
    assert!(!is_omml_root(&non_math));

    let measurer = test_measurer();
    let style = ResolvedRunStyle::default();
    let part = PartId::new("word/document.xml").unwrap();
    let ctx = OmmlLayoutContext {
        part_id: &part,
        paragraph_id: NodeId(10),
        utf16_offset: 3,
        base_style: &style,
        measurer: &measurer,
    };

    let inline_res = layout_omml_root(&m_root, ctx);
    assert_eq!(inline_res.align, OmmlParaAlign::Left);
    assert!(inline_res.math.rect.width() > 0.0);

    let mut para_res = layout_omml_root(&para_right, ctx);
    assert_eq!(para_res.align, OmmlParaAlign::Right);
    let orig_x0 = para_res.math.rect.x0;
    let orig_base_y = para_res.math.baseline_y_pt;
    shift_math_layout_box(&mut para_res.math, 0.0, 0.0);
    assert_eq!(para_res.math.rect.x0, orig_x0);
    shift_math_layout_box(&mut para_res.math, 12.0, 8.0);
    assert!((para_res.math.rect.x0 - (orig_x0 + 12.0)).abs() < 1e-6);
    assert!((para_res.math.baseline_y_pt - (orig_base_y + 8.0)).abs() < 1e-6);
}

#[test]
fn fraction_script_and_radical_variants_lay_out_rules_and_paths() {
    let measurer = test_measurer();
    let style = ResolvedRunStyle::default();
    let part = PartId::new("word/document.xml").unwrap();
    let ctx = OmmlLayoutContext {
        part_id: &part,
        paragraph_id: NodeId(11),
        utf16_offset: 0,
        base_style: &style,
        measurer: &measurer,
    };

    let make_frac = |ftype: &str| {
        omml_node(
            "f",
            Vec::new(),
            vec![
                omml_node(
                    "fPr",
                    Vec::new(),
                    vec![omml_node("type", vec![omml_attr("val", ftype)], Vec::new())],
                ),
                omml_node("num", Vec::new(), vec![math_run("a+b", false)]),
                omml_node("den", Vec::new(), vec![math_run("c", true)]),
            ],
        )
    };
    let root_frac = omml_el(
        "oMath",
        Vec::new(),
        vec![
            make_frac("bar"),
            make_frac("noBar"),
            make_frac("skw"),
            make_frac("lin"),
        ],
    );
    let frac_res = layout_omml_root(&root_frac, ctx);
    // Only "bar" emits a fraction rule; noBar/skw/lin emit 0 rules.
    assert_eq!(frac_res.math.rules.len(), 1);
    assert!(frac_res.math.runs.len() >= 4);

    let scripts_root = omml_el(
        "oMath",
        Vec::new(),
        vec![
            omml_node(
                "sSup",
                Vec::new(),
                vec![
                    e_box(vec![math_run("x", false)]),
                    omml_node("sup", Vec::new(), vec![math_run("2", false)]),
                ],
            ),
            omml_node(
                "sSub",
                Vec::new(),
                vec![
                    e_box(vec![math_run("y", false)]),
                    omml_node("sub", Vec::new(), vec![math_run("i", false)]),
                ],
            ),
            omml_node(
                "sSubSup",
                Vec::new(),
                vec![
                    e_box(vec![math_run("z", false)]),
                    omml_node("sub", Vec::new(), vec![math_run("0", false)]),
                    omml_node("sup", Vec::new(), vec![math_run("n", false)]),
                ],
            ),
            omml_node(
                "sPre",
                Vec::new(),
                vec![
                    omml_node("sub", Vec::new(), vec![math_run("k", false)]),
                    omml_node("sup", Vec::new(), vec![math_run("m", false)]),
                    e_box(vec![math_run("F", false)]),
                ],
            ),
            omml_node(
                "rad",
                Vec::new(),
                vec![
                    omml_node("deg", Vec::new(), vec![math_run("3", false)]),
                    e_box(vec![math_run("x", false)]),
                ],
            ),
            omml_node(
                "rad",
                Vec::new(),
                vec![
                    omml_node(
                        "radPr",
                        Vec::new(),
                        vec![omml_node(
                            "degHide",
                            vec![omml_attr("val", "1")],
                            Vec::new(),
                        )],
                    ),
                    omml_node("deg", Vec::new(), vec![math_run("9", false)]),
                    e_box(vec![math_run("y", false)]),
                ],
            ),
        ],
    );
    let script_res = layout_omml_root(&scripts_root, ctx);
    assert_eq!(script_res.math.paths.len(), 2);
    assert_eq!(script_res.math.rules.len(), 2);
    assert!(script_res.math.rect.height() > 10.0);
}

#[test]
fn delimiters_nary_matrix_group_chr_and_bounds_cover_all_branches() {
    let measurer = test_measurer();
    let style = ResolvedRunStyle::default();
    let part = PartId::new("word/document.xml").unwrap();
    let ctx = OmmlLayoutContext {
        part_id: &part,
        paragraph_id: NodeId(12),
        utf16_offset: 0,
        base_style: &style,
        measurer: &measurer,
    };

    // Tall delimiter containing stacked fraction exercises stretched path branches for [, ], {, }, (, ), |.
    let tall_frac = omml_node(
        "f",
        Vec::new(),
        vec![
            omml_node("num", Vec::new(), vec![math_run("1", false)]),
            omml_node("den", Vec::new(), vec![math_run("2", false)]),
        ],
    );
    let mut delims = Vec::new();
    for (beg, end_c) in [("(", ")"), ("[", "]"), ("{", "}"), ("|", "<")] {
        delims.push(omml_node(
            "d",
            Vec::new(),
            vec![
                omml_node(
                    "dPr",
                    Vec::new(),
                    vec![
                        omml_node("begChr", vec![omml_attr("val", beg)], Vec::new()),
                        omml_node("endChr", vec![omml_attr("val", end_c)], Vec::new()),
                        omml_node("sepChr", vec![omml_attr("val", "|")], Vec::new()),
                    ],
                ),
                e_box(vec![tall_frac.clone()]),
                e_box(vec![tall_frac.clone()]),
            ],
        ));
    }
    delims.push(omml_node(
        "nary",
        Vec::new(),
        vec![
            omml_node(
                "naryPr",
                Vec::new(),
                vec![
                    omml_node("chr", vec![omml_attr("val", "∑")], Vec::new()),
                    omml_node("limLoc", vec![omml_attr("val", "undOvr")], Vec::new()),
                ],
            ),
            omml_node("sub", Vec::new(), vec![math_run("i=1", false)]),
            omml_node("sup", Vec::new(), vec![math_run("N", false)]),
            e_box(vec![math_run("i", false)]),
        ],
    ));
    delims.push(omml_node(
        "nary",
        Vec::new(),
        vec![
            omml_node("sub", Vec::new(), vec![math_run("0", false)]),
            omml_node("sup", Vec::new(), vec![math_run("1", false)]),
            e_box(vec![math_run("dx", false)]),
        ],
    ));
    delims.push(omml_node(
        "m",
        Vec::new(),
        vec![
            omml_node(
                "mr",
                Vec::new(),
                vec![
                    e_box(vec![math_run("1", false)]),
                    e_box(vec![math_run("0", false)]),
                ],
            ),
            omml_node(
                "mr",
                Vec::new(),
                vec![
                    e_box(vec![math_run("0", false)]),
                    e_box(vec![math_run("1", false)]),
                ],
            ),
        ],
    ));
    delims.push(omml_node("m", Vec::new(), Vec::new()));
    delims.push(omml_node(
        "acc",
        Vec::new(),
        vec![e_box(vec![math_run("v", false)])],
    ));
    delims.push(omml_node(
        "bar",
        Vec::new(),
        vec![
            omml_node(
                "barPr",
                Vec::new(),
                vec![omml_node("pos", vec![omml_attr("val", "bot")], Vec::new())],
            ),
            e_box(vec![math_run("u", false)]),
        ],
    ));
    delims.push(omml_node(
        "bar",
        Vec::new(),
        vec![e_box(vec![math_run("w", false)])],
    ));
    delims.push(omml_node(
        "eqArr",
        Vec::new(),
        vec![
            e_box(vec![math_run("a=1", false)]),
            e_box(vec![math_run("b=2", false)]),
        ],
    ));
    delims.push(omml_node(
        "func",
        Vec::new(),
        vec![
            omml_node("fName", Vec::new(), vec![math_run("sin", true)]),
            e_box(vec![math_run("t", false)]),
        ],
    ));
    delims.push(omml_node(
        "limLow",
        Vec::new(),
        vec![
            e_box(vec![math_run("lim", true)]),
            omml_node("lim", Vec::new(), vec![math_run("x→0", false)]),
        ],
    ));
    delims.push(omml_node(
        "limUpp",
        Vec::new(),
        vec![
            e_box(vec![math_run("op", true)]),
            omml_node("lim", Vec::new(), vec![math_run("*", false)]),
        ],
    ));
    for (pos, vert, chr) in [
        ("top", "top", "\u{23DE}"),
        ("bot", "bot", "["),
        ("top", "base", "("),
        ("bot", "base", "_"),
        ("bot", "base", "~"),
    ] {
        delims.push(omml_node(
            "groupChr",
            Vec::new(),
            vec![
                omml_node(
                    "groupChrPr",
                    Vec::new(),
                    vec![
                        omml_node("pos", vec![omml_attr("val", pos)], Vec::new()),
                        omml_node("vertJc", vec![omml_attr("val", vert)], Vec::new()),
                        omml_node("chr", vec![omml_attr("val", chr)], Vec::new()),
                    ],
                ),
                e_box(vec![math_run("ab", false)]),
            ],
        ));
    }
    delims.push(omml_node(
        "borderBox",
        Vec::new(),
        vec![e_box(vec![math_run("M", false)])],
    ));
    delims.push(omml_node(
        "phant",
        Vec::new(),
        vec![e_box(vec![math_run("hide", false)])],
    ));
    delims.push(omml_node(
        "box",
        Vec::new(),
        vec![e_box(vec![math_run("b", false)])],
    ));

    let complex_root = omml_el("oMath", Vec::new(), delims);
    let res = layout_omml_root(&complex_root, ctx);
    assert!(res.math.paths.len() >= 10);
    assert!(res.math.rules.len() >= 7);
    assert!(res.math.rect.width() > 50.0);

    // Exceeding MAX_MATH_DEPTH returns bounded placeholder instead of overflowing stack.
    let mut deep = math_run("deep", false);
    for _ in 0..=MAX_MATH_DEPTH {
        deep = omml_node("box", Vec::new(), vec![deep]);
    }
    let deep_root = omml_el("oMath", Vec::new(), vec![deep]);
    let deep_res = layout_omml_root(&deep_root, ctx);
    assert!(deep_res.math.rect.width() >= 1.0);

    // Exceeding MAX_MATH_NODES caps visited nodes cleanly.
    let many: Vec<OoxmlNode> = (0..=MAX_MATH_NODES).map(|_| math_run("a", false)).collect();
    let wide_root = omml_el("oMath", Vec::new(), many);
    let wide_res = layout_omml_root(&wide_root, ctx);
    assert!(wide_res.math.rect.width() > 0.0);
}

#[test]
fn latex_omml_layout_and_equation_rendering() {
    use rocx_store::{NodeIdAllocator, latex_omml::latex_to_omml};

    let measurer = test_measurer();
    let style = ResolvedRunStyle::default();
    let part = PartId::new("word/document.xml").unwrap();
    let ctx = OmmlLayoutContext {
        part_id: &part,
        paragraph_id: NodeId(99),
        utf16_offset: 0,
        base_style: &style,
        measurer: &measurer,
    };
    let mut alloc = NodeIdAllocator::new();

    // 1. \binom{n}{k}: no fraction bar rule, two stretched parentheses paths.
    let binom_el = latex_to_omml(r"\binom{n}{k}", false, &mut alloc).expect("binom");
    let binom_res = layout_omml_root(&binom_el, ctx);
    assert_eq!(binom_res.math.rules.len(), 0);
    assert_eq!(binom_res.math.paths.len(), 2);
    assert!(binom_res.math.rect.height() > 14.0);

    // 2. Single-sided cases: only left stretched brace (1 path), zero right delimiter path.
    let cases_el = latex_to_omml(
        r"\begin{cases} x^2 & x \geq 0 \\ -x & x < 0 \end{cases}",
        true,
        &mut alloc,
    )
    .expect("cases");
    let cases_res = layout_omml_root(&cases_el, ctx);
    assert_eq!(cases_res.math.paths.len(), 1);
    assert!(cases_res.math.runs.len() >= 4);

    // 3. <m:bar>, <m:groupChr>, and <m:rPr> bold/blackboard styling.
    let styled_el = latex_to_omml(
            r"\overline{x} + \underline{y} + \overbrace{a+b} + \underbrace{c+d} + \mathbf{v} + \mathbb{R}",
            false,
            &mut alloc,
        )
        .expect("styled");
    let styled_res = layout_omml_root(&styled_el, ctx);
    assert!(styled_res.math.rules.len() >= 2);
    assert!(styled_res.math.paths.len() >= 2);
    assert!(styled_res.math.runs.len() >= 4);
    let distinct_font_keys: std::collections::BTreeSet<_> =
        styled_res.math.runs.iter().map(|r| r.font_key).collect();
    assert!(
        distinct_font_keys.len() >= 2,
        "bold/blackboard runs should select distinct font face from italic default"
    );
}

fn wml_attr(name: &str, value: &str) -> OoxmlAttribute {
    OoxmlAttribute {
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(name),
        prefix: Some(Arc::from("w")),
        value: Box::from(value),
    }
}

fn wml_node(local: &str, attrs: Vec<OoxmlAttribute>, children: Vec<OoxmlNode>) -> OoxmlNode {
    OoxmlNode::Element(Arc::new(OoxmlElement {
        id: NodeId(3),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(local),
        meta: None,
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    }))
}

#[test]
fn task_4_3_phant_border_box_eq_arr_w_rpr_and_delim_props() {
    let measurer = test_measurer();
    let style = ResolvedRunStyle::default();
    let part = PartId::new("word/document.xml").unwrap();
    let ctx = OmmlLayoutContext {
        part_id: &part,
        paragraph_id: NodeId(101),
        utf16_offset: 0,
        base_style: &style,
        measurer: &measurer,
    };

    // 1. m:phantPr: show=0 hides runs, show=1 keeps runs, zeroWid/zeroAsc/zeroDesc zero dimensions.
    let hidden_phant = omml_el(
        "oMath",
        Vec::new(),
        vec![omml_node(
            "phant",
            Vec::new(),
            vec![
                omml_node(
                    "phantPr",
                    Vec::new(),
                    vec![
                        omml_node("show", vec![omml_attr("val", "0")], Vec::new()),
                        omml_node("zeroAsc", vec![omml_attr("val", "1")], Vec::new()),
                        omml_node("zeroDesc", vec![omml_attr("val", "1")], Vec::new()),
                        omml_node("transp", vec![omml_attr("val", "1")], Vec::new()),
                    ],
                ),
                e_box(vec![math_run("wider", false)]),
            ],
        )],
    );
    let hp_res = layout_omml_root(&hidden_phant, ctx);
    assert!(hp_res.math.runs.is_empty());
    assert!(hp_res.math.rect.width() > 10.0);

    let smash_phant = omml_el(
        "oMath",
        Vec::new(),
        vec![omml_node(
            "phant",
            Vec::new(),
            vec![
                omml_node(
                    "phantPr",
                    Vec::new(),
                    vec![
                        omml_node("show", vec![omml_attr("val", "1")], Vec::new()),
                        omml_node("zeroWid", vec![omml_attr("val", "1")], Vec::new()),
                    ],
                ),
                e_box(vec![math_run("vis", false)]),
            ],
        )],
    );
    let sp_res = layout_omml_root(&smash_phant, ctx);
    assert_eq!(sp_res.math.runs.len(), 1);
    assert_eq!(sp_res.math.rect.width(), 1.0); // zeroWid collapsed width to minimum 1.0

    // 2. m:borderBoxPr: hide all 4 borders, keep strikeH + strikeV + strikeBLTR + strikeTLBR.
    let bb_el = omml_el(
        "oMath",
        Vec::new(),
        vec![omml_node(
            "borderBox",
            Vec::new(),
            vec![
                omml_node(
                    "borderBoxPr",
                    Vec::new(),
                    vec![
                        omml_node("hideTop", vec![omml_attr("val", "1")], Vec::new()),
                        omml_node("hideBot", vec![omml_attr("val", "1")], Vec::new()),
                        omml_node("hideLeft", vec![omml_attr("val", "1")], Vec::new()),
                        omml_node("hideRight", vec![omml_attr("val", "1")], Vec::new()),
                        omml_node("strikeH", vec![omml_attr("val", "1")], Vec::new()),
                        omml_node("strikeV", vec![omml_attr("val", "1")], Vec::new()),
                        omml_node("strikeBLTR", vec![omml_attr("val", "1")], Vec::new()),
                        omml_node("strikeTLBR", vec![omml_attr("val", "1")], Vec::new()),
                    ],
                ),
                e_box(vec![math_run("X", false)]),
            ],
        )],
    );
    let bb_res = layout_omml_root(&bb_el, ctx);
    assert_eq!(bb_res.math.rules.len(), 2); // strikeH + strikeV only
    assert_eq!(bb_res.math.paths.len(), 2); // strikeBLTR + strikeTLBR

    // 3. m:eqArr with <m:aln/> column alignment + m:eqArrPr (rSpRule=2, maxDist=1, objDist=1, baseJc=top).
    let eq_arr = omml_el(
        "oMath",
        Vec::new(),
        vec![omml_node(
            "eqArr",
            Vec::new(),
            vec![
                omml_node(
                    "eqArrPr",
                    Vec::new(),
                    vec![
                        omml_node("baseJc", vec![omml_attr("val", "top")], Vec::new()),
                        omml_node("maxDist", vec![omml_attr("val", "1")], Vec::new()),
                        omml_node("objDist", vec![omml_attr("val", "1")], Vec::new()),
                        omml_node("rSpRule", vec![omml_attr("val", "2")], Vec::new()),
                        omml_node("rSp", vec![omml_attr("val", "240")], Vec::new()),
                    ],
                ),
                e_box(vec![
                    math_run("x", false),
                    omml_node("aln", Vec::new(), Vec::new()),
                    math_run("=1", false),
                ]),
                e_box(vec![
                    math_run("longName", false),
                    omml_node("aln", Vec::new(), Vec::new()),
                    math_run("=2", false),
                ]),
            ],
        )],
    );
    let eq_res = layout_omml_root(&eq_arr, ctx);
    assert_eq!(eq_res.math.runs.len(), 4);
    // Column 1 ("=1" and "=2") must align at the exact same X coordinate!
    assert!(
        (eq_res.math.runs[1].x_pt - eq_res.math.runs[3].x_pt).abs() < 1e-4,
        "expected & aligned column x to match: {} vs {}",
        eq_res.math.runs[1].x_pt,
        eq_res.math.runs[3].x_pt
    );
    assert!(eq_res.math.runs[0].x_pt > eq_res.math.runs[2].x_pt + 5.0);

    // 4. m:r with w:rPr (color, sz, highlight, u, strike) + m:lit + m:nor.
    let t_leaf = |s: &str| {
        omml_node(
            "t",
            Vec::new(),
            vec![OoxmlNode::Text(Arc::new(OoxmlText {
                id: NodeId(9),
                value: Box::from(s),
            }))],
        )
    };
    let styled_runs = omml_el(
        "oMath",
        Vec::new(),
        vec![
            omml_node(
                "r",
                Vec::new(),
                vec![
                    omml_node(
                        "rPr",
                        Vec::new(),
                        vec![omml_node("lit", Vec::new(), Vec::new())],
                    ),
                    wml_node(
                        "rPr",
                        Vec::new(),
                        vec![
                            wml_node("color", vec![wml_attr("val", "CC2211")], Vec::new()),
                            wml_node("sz", vec![wml_attr("val", "32")], Vec::new()),
                            wml_node("highlight", vec![wml_attr("val", "cyan")], Vec::new()),
                            wml_node("u", vec![wml_attr("val", "single")], Vec::new()),
                            wml_node("strike", vec![wml_attr("val", "1")], Vec::new()),
                        ],
                    ),
                    t_leaf("K"),
                ],
            ),
            omml_node(
                "r",
                Vec::new(),
                vec![
                    omml_node(
                        "rPr",
                        Vec::new(),
                        vec![omml_node("nor", Vec::new(), Vec::new())],
                    ),
                    t_leaf("plain"),
                ],
            ),
        ],
    );
    let sr_res = layout_omml_root(&styled_runs, ctx);
    assert_eq!(sr_res.math.runs.len(), 2);
    assert_eq!(
        sr_res.math.runs[0].color,
        crate::theme::RgbColor::new(0xCC, 0x22, 0x11)
    );
    assert!((sr_res.math.runs[0].font_size_pt - 16.0).abs() < 1e-4);
    assert!(sr_res.math.runs[0].strike);
    assert_eq!(
        sr_res.math.runs[0].underline,
        crate::cascade::UnderlineStyle::Single
    );
    assert_eq!(sr_res.math.shadings.len(), 1);

    // 5. m:dPr: grow="0" emits glyph runs without stretched BezPaths; shp="match" differs from centered.
    let tall_frac = omml_node(
        "f",
        Vec::new(),
        vec![
            omml_node("num", Vec::new(), vec![math_run("1", false)]),
            omml_node("den", Vec::new(), vec![math_run("2", false)]),
        ],
    );
    let no_grow = omml_el(
        "oMath",
        Vec::new(),
        vec![omml_node(
            "d",
            Vec::new(),
            vec![
                omml_node(
                    "dPr",
                    Vec::new(),
                    vec![omml_node("grow", vec![omml_attr("val", "0")], Vec::new())],
                ),
                e_box(vec![tall_frac]),
            ],
        )],
    );
    let ng_res = layout_omml_root(&no_grow, ctx);
    assert_eq!(ng_res.math.paths.len(), 0);
    assert!(ng_res.math.runs.len() >= 4);

    let asym_box = omml_node(
        "sSup",
        Vec::new(),
        vec![
            e_box(vec![math_run("x", false)]),
            omml_node(
                "sup",
                Vec::new(),
                vec![omml_node(
                    "f",
                    Vec::new(),
                    vec![
                        omml_node("num", Vec::new(), vec![math_run("a", false)]),
                        omml_node("den", Vec::new(), vec![math_run("b", false)]),
                    ],
                )],
            ),
        ],
    );
    let mk_delim_shp = |shp: &str| {
        omml_el(
            "oMath",
            Vec::new(),
            vec![omml_node(
                "d",
                Vec::new(),
                vec![
                    omml_node(
                        "dPr",
                        Vec::new(),
                        vec![omml_node("shp", vec![omml_attr("val", shp)], Vec::new())],
                    ),
                    e_box(vec![asym_box.clone()]),
                ],
            )],
        )
    };
    let centered_res = layout_omml_root(&mk_delim_shp("centered"), ctx);
    let match_res = layout_omml_root(&mk_delim_shp("match"), ctx);
    assert!(
        centered_res.math.descent_pt > match_res.math.descent_pt,
        "centered delimiter extends symmetrically below axis ({}) vs match ({})",
        centered_res.math.descent_pt,
        match_res.math.descent_pt
    );
}

#[test]
fn task_4_3_opentype_math_table_metrics_and_assembly_wire_into_layout() {
    use rocx_fonts::{
        FontFallbackSpec, FontKey, FontRegistry, MathFontMetrics, MathGlyphAssembly,
        MathGlyphPartPlacement, MathStretchAxis, MathStretchedGlyph, ShapedRun, ShapingOptions,
        TextMeasurer,
    };
    use unicode_script::Script;

    struct MockMathMeasurer {
        inner: ShapedTextMeasurer,
        math_key: FontKey,
    }

    impl TextMeasurer for MockMathMeasurer {
        fn shape_text(
            &self,
            text: &str,
            font_spec: &FontFallbackSpec<'_>,
            is_rtl: bool,
            script: Script,
            opts: &ShapingOptions,
        ) -> Result<ShapedRun, rocx_fonts::FontError> {
            self.inner.shape_text(text, font_spec, is_rtl, script, opts)
        }

        fn font_line_metrics(&self, family: &str, size_pt: f64, bold: bool) -> (f64, f64, f64) {
            self.inner.font_line_metrics(family, size_pt, bold)
        }

        fn space_width_pt(&self, family: &str, size_pt: f64) -> f64 {
            self.inner.space_width_pt(family, size_pt)
        }

        fn math_metrics(&self, _spec: &FontFallbackSpec<'_>, size_pt: f64) -> MathFontMetrics {
            let mut m = MathFontMetrics::heuristic(size_pt);
            m.has_math_table = true;
            m.font_key = Some(self.math_key);
            m.fraction_rule_thickness_pt = 2.0;
            m.axis_height_pt = 0.30 * size_pt;
            m.script_percent_scale_down = 0.75;
            m
        }

        fn stretch_math_glyph(
            &self,
            font_key: FontKey,
            ch: char,
            axis: MathStretchAxis,
            _size_pt: f64,
            target_extent_pt: f64,
        ) -> Option<MathStretchedGlyph> {
            if ch == '(' {
                return Some(MathStretchedGlyph::Assembly(MathGlyphAssembly {
                    font_key,
                    axis,
                    parts: vec![
                        MathGlyphPartPlacement {
                            glyph_id: 10,
                            offset_pt: 0.0,
                            full_advance_pt: 12.0,
                            advance_width_pt: 5.0,
                        },
                        MathGlyphPartPlacement {
                            glyph_id: 11,
                            offset_pt: 10.0,
                            full_advance_pt: target_extent_pt.max(12.0),
                            advance_width_pt: 5.0,
                        },
                    ],
                    total_advance_pt: target_extent_pt.max(22.0),
                    cross_advance_pt: 5.0,
                    italics_correction_pt: 0.5,
                }));
            }
            if ch == '√' {
                return Some(MathStretchedGlyph::Variant {
                    font_key,
                    glyph_id: 42,
                    advance_pt: target_extent_pt,
                    advance_width_pt: 8.0,
                    italics_correction_pt: 0.0,
                });
            }
            None
        }

        fn math_glyph_italic_correction(
            &self,
            _font_key: FontKey,
            _glyph_id: u32,
            _size_pt: f64,
        ) -> f64 {
            2.5
        }

        fn math_glyph_top_accent_attachment(
            &self,
            _font_key: FontKey,
            _glyph_id: u32,
            _size_pt: f64,
        ) -> Option<f64> {
            Some(3.0)
        }
    }

    let reg = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let face_key = reg
        .resolve(&rocx_fonts::FontResolveQuery {
            family: "Carlito",
            ..Default::default()
        })
        .unwrap()
        .key;
    let mock = MockMathMeasurer {
        inner: ShapedTextMeasurer::new(reg),
        math_key: face_key,
    };
    let style = ResolvedRunStyle::default();
    let part = PartId::new("word/document.xml").unwrap();
    let ctx = OmmlLayoutContext {
        part_id: &part,
        paragraph_id: NodeId(202),
        utf16_offset: 0,
        base_style: &style,
        measurer: &mock,
    };

    let expr = omml_el(
        "oMath",
        Vec::new(),
        vec![
            omml_node(
                "d",
                Vec::new(),
                vec![e_box(vec![omml_node(
                    "f",
                    Vec::new(),
                    vec![
                        omml_node("num", Vec::new(), vec![math_run("a", false)]),
                        omml_node("den", Vec::new(), vec![math_run("b", false)]),
                    ],
                )])],
            ),
            omml_node("rad", Vec::new(), vec![e_box(vec![math_run("x", false)])]),
            omml_node(
                "sSup",
                Vec::new(),
                vec![
                    e_box(vec![math_run("f", false)]),
                    omml_node("sup", Vec::new(), vec![math_run("2", false)]),
                ],
            ),
            omml_node("acc", Vec::new(), vec![e_box(vec![math_run("v", false)])]),
        ],
    );
    let res = layout_omml_root(&expr, ctx);
    // '(' used MATH GlyphAssembly (glyph_ids 10, 11) and '√' used MATH Variant (glyph_id 42)!
    assert!(res.math.runs.iter().any(|r| {
        r.glyphs
            .iter()
            .any(|g| g.glyph_id == 10 || g.glyph_id == 11)
    }));
    assert!(
        res.math
            .runs
            .iter()
            .any(|r| r.glyphs.iter().any(|g| g.glyph_id == 42))
    );
    // Fraction rule thickness from MATH table = 2.0
    assert!(
        res.math
            .rules
            .iter()
            .any(|r| (r.height() - 2.0).abs() < 1e-6)
    );
}
