use super::{
    ACCENTS, Arc, LATEX_NAMED_COLORS, MATH_FUNCTIONS, MATH_SYMBOLS, MAX_REVERSE_OMML_DEPTH,
    MAX_REVERSE_OMML_NODES, NARY_OPS, OoxmlElement, OoxmlNode, ReverseCtx, XmlNamespace,
    ends_with_alpha_macro, is_bare_script_token,
};

pub(super) fn emit_sub_to_string(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) -> String {
    let mut sub = ReverseCtx {
        visited: ctx.visited,
        out: String::new(),
    };
    emit_omml_children(el, depth + 1, &mut sub);
    ctx.visited = sub.visited;
    sub.out
}

pub(super) fn emit_omml_children(container: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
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

pub(super) fn emit_omml_node(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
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

pub(super) fn emit_border_box_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
    let inner = find_child(el, "e")
        .map(|e| emit_sub_to_string(e, depth, ctx))
        .unwrap_or_default();
    let pr = find_child(el, "borderBoxPr");
    let flag = |name: &str| {
        pr.and_then(|p| find_child(p, name))
            .is_some_and(on_off_attr)
    };
    let all_hidden = flag("hideTop") && flag("hideBot") && flag("hideLeft") && flag("hideRight");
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

pub(super) fn emit_phantom_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
    let inner = find_child(el, "e")
        .map(|e| emit_sub_to_string(e, depth, ctx))
        .unwrap_or_default();
    let pr = find_child(el, "phantPr");
    let flag = |name: &str| {
        pr.and_then(|p| find_child(p, name))
            .is_some_and(on_off_attr)
    };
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

pub(super) fn emit_math_run_latex(el: &OoxmlElement, ctx: &mut ReverseCtx) {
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

pub(super) fn emit_styled_run_body(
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

pub(super) fn emit_math_text_latex(raw: &str, escape_delims: bool, ctx: &mut ReverseCtx) {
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

pub(super) fn escape_latex_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '{' | '}' | '%' | '$' | '&' | '#' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub(super) fn emit_fraction_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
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

pub(super) fn emit_radical_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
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

pub(super) fn emit_script_latex(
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

pub(super) fn consume_delim_after_macro(rest: &str) -> Option<usize> {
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

pub(super) fn macro_keyword_boundary(rest: &str) -> bool {
    rest.chars()
        .next()
        .is_some_and(|c| !c.is_ascii_alphabetic())
}

pub(super) fn is_atomic_latex_expr(s: &str) -> bool {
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

pub(super) fn emit_prescript_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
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

pub(super) fn emit_nary_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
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

pub(super) fn emit_delim_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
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

pub(super) fn delim_char_to_latex(delim: &str) -> String {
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

pub(super) fn emit_matrix_latex(
    el: &OoxmlElement,
    env_name: &str,
    depth: usize,
    ctx: &mut ReverseCtx,
) {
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

pub(super) fn emit_eq_arr_latex(
    el: &OoxmlElement,
    env_name: &str,
    depth: usize,
    ctx: &mut ReverseCtx,
) {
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

pub(super) fn emit_accent_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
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

pub(super) fn emit_bar_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx) {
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

pub(super) fn emit_group_chr_latex(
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

pub(super) fn emit_lim_latex(el: &OoxmlElement, depth: usize, ctx: &mut ReverseCtx, upper: bool) {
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

pub(super) fn single_non_pr_element(el: &OoxmlElement) -> Option<&OoxmlElement> {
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

pub(super) fn parse_latex_color(spec: &str) -> Option<[u8; 3]> {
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

pub(super) fn color_hex_to_latex(val: &str) -> Option<String> {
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

pub(super) fn find_child<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    el.children.iter().find_map(|c| match c {
        OoxmlNode::Element(ce) if ce.local_name.as_ref() == local => Some(ce.as_ref()),
        _ => None,
    })
}

pub(super) fn val_attr(el: &OoxmlElement) -> Option<&str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == "val")
        .map(|a| a.value.as_ref())
}

pub(super) fn on_off_attr(el: &OoxmlElement) -> bool {
    match val_attr(el).map(str::trim) {
        None => true,
        Some(v) => {
            v.eq_ignore_ascii_case("1")
                || v.eq_ignore_ascii_case("true")
                || v.eq_ignore_ascii_case("on")
        }
    }
}

pub(super) fn collect_text_of(el: &OoxmlElement) -> String {
    let mut out = String::new();
    for ch in &el.children {
        if let OoxmlNode::Text(t) = ch {
            out.push_str(&t.value);
        }
    }
    out
}

pub(super) fn is_omml_pr_tag(local: &str) -> bool {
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
