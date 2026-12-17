use super::{
    Arc, BorderBoxKind, LatexError, MATH_SYMBOLS, MAX_LATEX_LEN, MathNode, MathRunStyle, NodeId,
    NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlText, Parser,
    PhantomKind, PrefixTag, ReverseCtx, RunFormat, SYMBOL_ALIASES, StopKind, XmlNamespace,
    emit_omml_children, emit_omml_node, is_valid_xml_text,
};

pub(super) fn err_at(offset: usize, message: impl Into<String>) -> LatexError {
    LatexError {
        offset,
        message: message.into(),
    }
}

pub(super) fn wrap_matrix_delimiter(env: &str, matrix: MathNode) -> MathNode {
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

pub(super) fn lookup_symbol_unicode(cmd: &str) -> Option<&'static str> {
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

pub(super) fn wrap_omath_display(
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

pub(super) fn omml_attr(name: &str, value: &str) -> OoxmlAttribute {
    OoxmlAttribute {
        namespace: XmlNamespace::Omml,
        local_name: Arc::from(name),
        prefix: Some(Arc::from("m")),
        value: Box::from(value),
    }
}

pub(super) fn omml_elem(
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

pub(super) fn omml_node(
    local_name: &str,
    attributes: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    OoxmlNode::Element(omml_elem(alloc.alloc(), local_name, attributes, children))
}

pub(super) fn omml_val_child(
    local_name: &str,
    val: &str,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    omml_node(local_name, vec![omml_attr("val", val)], Vec::new(), alloc)
}

pub(super) fn build_rpr(style: MathRunStyle, alloc: &mut NodeIdAllocator) -> Option<OoxmlNode> {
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

pub(super) fn wml_elem(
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

pub(super) fn wml_val_attr(val: &str) -> OoxmlAttribute {
    OoxmlAttribute {
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("val"),
        prefix: Some(Arc::from("w")),
        value: Box::from(val),
    }
}

pub(super) fn build_w_rpr_color(
    color: Option<[u8; 3]>,
    alloc: &mut NodeIdAllocator,
) -> Option<OoxmlNode> {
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

pub(super) fn build_math_run(text: &str, fmt: RunFormat, alloc: &mut NodeIdAllocator) -> OoxmlNode {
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

pub(super) fn flush_pending_run(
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

pub(super) fn build_omml_nodes(nodes: &[MathNode], alloc: &mut NodeIdAllocator) -> Vec<OoxmlNode> {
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

pub(super) fn build_omml_container(
    local: &str,
    nodes: &[MathNode],
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let children = build_omml_nodes(nodes, alloc);
    omml_node(local, Vec::new(), children, alloc)
}

pub(super) fn build_omml_single(node: &MathNode, alloc: &mut NodeIdAllocator) -> OoxmlNode {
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

pub(super) fn build_omml_border_box(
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

pub(super) fn build_omml_phantom(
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

pub(super) fn build_omml_fraction(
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

pub(super) fn build_omml_radical(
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

pub(super) fn build_omml_script(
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

pub(super) fn build_omml_prescript(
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

pub(super) fn build_omml_nary(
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

pub(super) fn build_omml_delim(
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

pub(super) fn build_omml_matrix(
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

pub(super) fn build_omml_group_chr(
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

pub(super) fn ends_with_alpha_macro(s: &str) -> bool {
    let Some(pos) = s.rfind('\\') else {
        return false;
    };
    let tail = &s[pos + 1..];
    !tail.is_empty() && tail.chars().all(|c| c.is_ascii_alphabetic())
}

pub(super) fn is_bare_script_token(s: &str) -> bool {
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
