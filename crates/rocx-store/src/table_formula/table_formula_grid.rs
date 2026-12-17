use super::{
    BTreeMap, CellCoord, Direction, EvalContext, Expr, FormulaError, FormulaFunc,
    MAX_FORMULA_DEPTH, MAX_FORMULA_LEN, MAX_FORMULA_NODES, MAX_SWITCH_PICTURE_LEN,
    MAX_TABLE_COLS_FOR_FORMULA, MAX_TABLE_ROWS_FOR_FORMULA, NodeId, NodeKind, OoxmlElement, Parser,
    PictureSpec, TableFormulaCell, TableFormulaGrid, TableMatrix, Token, is_valid_xml_text,
    project_final_paragraph_text,
};

pub(super) fn tokenize_switch_args(rest: &str) -> Result<Vec<String>, FormulaError> {
    let mut tokens = Vec::new();
    let mut chars = rest.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if ch == '"' {
            tokens.push(read_quoted_switch_token(&mut chars)?);
        } else {
            tokens.push(read_bare_switch_token(&mut chars));
        }
    }
    Ok(tokens)
}

pub(super) fn read_quoted_switch_token(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> Result<String, FormulaError> {
    chars.next();
    let mut buf = String::new();
    for c in chars.by_ref() {
        if c == '"' {
            return Ok(buf);
        }
        buf.push(c);
    }
    Err(FormulaError::Syntax)
}

pub(super) fn read_bare_switch_token(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> String {
    let mut buf = String::new();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() || (c == '\\' && !buf.is_empty()) {
            break;
        }
        buf.push(c);
        chars.next();
        if buf.starts_with('\\') && buf.len() == 2 {
            break;
        }
    }
    buf
}

pub(super) fn parse_formula_switches(switch_part: &str) -> Result<Option<String>, FormulaError> {
    let tokens = tokenize_switch_args(switch_part)?;
    let mut picture = None;
    let mut idx = 0usize;
    while let Some(tok) = tokens.get(idx) {
        if tok == "\\#" {
            let arg = tokens.get(idx + 1).ok_or(FormulaError::Syntax)?;
            let trimmed = arg.trim();
            if trimmed.is_empty() || trimmed.len() > MAX_SWITCH_PICTURE_LEN {
                return Err(FormulaError::Syntax);
            }
            picture = Some(trimmed.to_owned());
            idx += 2;
        } else if tok == "\\*" {
            let arg = tokens.get(idx + 1).ok_or(FormulaError::Syntax)?;
            let upper = arg.to_ascii_uppercase();
            if !matches!(
                upper.as_str(),
                "MERGEFORMAT"
                    | "ARABIC"
                    | "ORDINAL"
                    | "CARDTEXT"
                    | "ORDTEXT"
                    | "ROMAN"
                    | "ALPHABETIC"
                    | "HEX"
            ) {
                return Err(FormulaError::Syntax);
            }
            idx += 2;
        } else {
            return Err(FormulaError::Syntax);
        }
    }
    Ok(picture)
}

/// Splits a Word formula field instruction into `(expr_without_leading_eq, optional_number_picture)`.
pub(super) fn split_formula_instruction(
    instr: &str,
) -> Result<(&str, Option<String>), FormulaError> {
    if !is_valid_xml_text(instr) || instr.contains(['\r', '\n']) {
        return Err(FormulaError::Syntax);
    }
    let trimmed = instr.trim();
    if !trimmed.starts_with('=') {
        return Err(FormulaError::Syntax);
    }
    if trimmed.len() > MAX_FORMULA_LEN {
        return Err(FormulaError::LimitExceeded);
    }
    let after_eq = trimmed[1..].trim();
    let (expr_part, switch_part) = match after_eq.find('\\') {
        Some(idx) => (after_eq[..idx].trim(), Some(after_eq[idx..].trim())),
        None => (after_eq, None),
    };
    if expr_part.is_empty() {
        return Err(FormulaError::Syntax);
    }
    let picture = match switch_part {
        Some(sw) => parse_formula_switches(sw)?,
        None => None,
    };
    Ok((expr_part, picture))
}

/// Extracts the expression portion of a formula field instruction (including leading `=`) without `\#`/`\*` switches.
#[must_use]
pub fn strip_formula_picture(instr: &str) -> String {
    match split_formula_instruction(instr) {
        Ok((expr_part, _)) => format!("={expr_part}"),
        Err(_) => instr.trim().to_owned(),
    }
}

/// Extracts the `\# "..."` numeric picture string from a formula field instruction, if present.
#[must_use]
pub fn extract_formula_picture(instr: &str) -> Option<String> {
    split_formula_instruction(instr)
        .ok()
        .and_then(|(_, pic)| pic)
}

pub(super) fn lex_number(bytes: &[u8], pos: &mut usize) -> Result<Token, FormulaError> {
    let start = *pos;
    while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
        *pos += 1;
    }
    if *pos < bytes.len() && bytes[*pos] == b'.' {
        *pos += 1;
        while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
            *pos += 1;
        }
    }
    if *pos < bytes.len() && matches!(bytes[*pos], b'e' | b'E') {
        let exp_pos = *pos;
        *pos += 1;
        if *pos < bytes.len() && matches!(bytes[*pos], b'+' | b'-') {
            *pos += 1;
        }
        let digit_start = *pos;
        while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
            *pos += 1;
        }
        if *pos == digit_start {
            *pos = exp_pos;
        }
    }
    let slice = std::str::from_utf8(&bytes[start..*pos]).map_err(|_| FormulaError::Syntax)?;
    if slice == "." {
        return Err(FormulaError::Syntax);
    }
    let val: f64 = slice.parse().map_err(|_| FormulaError::Syntax)?;
    if !val.is_finite() {
        return Err(FormulaError::LimitExceeded);
    }
    Ok(Token::Number(val))
}

pub(super) fn lex_ident(bytes: &[u8], pos: &mut usize) -> Result<Token, FormulaError> {
    let start = *pos;
    while *pos < bytes.len() && (bytes[*pos].is_ascii_alphanumeric() || bytes[*pos] == b'_') {
        *pos += 1;
    }
    let slice = std::str::from_utf8(&bytes[start..*pos]).map_err(|_| FormulaError::Syntax)?;
    Ok(Token::Ident(slice.to_owned()))
}

pub(super) fn lex_operator(bytes: &[u8], pos: &mut usize) -> Result<Token, FormulaError> {
    let next = bytes.get(*pos + 1).copied();
    let tok = match (bytes[*pos], next) {
        (b'<', Some(b'>')) | (b'!', Some(b'=')) => {
            *pos += 2;
            Token::Ne
        }
        (b'<', Some(b'=')) => {
            *pos += 2;
            Token::Le
        }
        (b'>', Some(b'=')) => {
            *pos += 2;
            Token::Ge
        }
        (b'<', _) => {
            *pos += 1;
            Token::Lt
        }
        (b'>', _) => {
            *pos += 1;
            Token::Gt
        }
        (b'=', _) => {
            *pos += 1;
            Token::Eq
        }
        (b'(', _) => {
            *pos += 1;
            Token::LParen
        }
        (b')', _) => {
            *pos += 1;
            Token::RParen
        }
        (b',', _) => {
            *pos += 1;
            Token::Comma
        }
        (b':', _) => {
            *pos += 1;
            Token::Colon
        }
        (b'+', _) => {
            *pos += 1;
            Token::Plus
        }
        (b'-', _) => {
            *pos += 1;
            Token::Minus
        }
        (b'*', _) => {
            *pos += 1;
            Token::Star
        }
        (b'/', _) => {
            *pos += 1;
            Token::Slash
        }
        (b'^', _) => {
            *pos += 1;
            Token::Caret
        }
        _ => return Err(FormulaError::Syntax),
    };
    Ok(tok)
}

pub(super) fn tokenize_expr(expr_part: &str) -> Result<Vec<Token>, FormulaError> {
    let bytes = expr_part.as_bytes();
    let mut pos = 0usize;
    let mut tokens = Vec::new();
    let max_tokens = MAX_FORMULA_NODES * 2 + 16;

    while pos < bytes.len() {
        let b = bytes[pos];
        if b.is_ascii_whitespace() {
            pos += 1;
            continue;
        }
        if tokens.len() >= max_tokens {
            return Err(FormulaError::LimitExceeded);
        }
        let tok = if b.is_ascii_digit() || b == b'.' {
            lex_number(bytes, &mut pos)?
        } else if b.is_ascii_alphabetic() {
            lex_ident(bytes, &mut pos)?
        } else {
            lex_operator(bytes, &mut pos)?
        };
        tokens.push(tok);
    }
    Ok(tokens)
}

pub(super) fn parse_cell_coord(ident: &str) -> Option<CellCoord> {
    let bytes = ident.as_bytes();
    let mut split = 0usize;
    while split < bytes.len() && bytes[split].is_ascii_alphabetic() {
        split += 1;
    }
    if split == 0 || split > 2 || split == bytes.len() {
        return None;
    }
    let col_bytes = &bytes[..split];
    let row_bytes = &bytes[split..];
    if !row_bytes.iter().all(u8::is_ascii_digit) || row_bytes[0] == b'0' {
        return None;
    }
    let mut col_1based = 0usize;
    for &b in col_bytes {
        let digit = usize::from(b.to_ascii_uppercase() - b'A') + 1;
        col_1based = col_1based * 26 + digit;
    }
    let row_1based = std::str::from_utf8(row_bytes)
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(usize::MAX);
    Some(CellCoord {
        row_0: row_1based.saturating_sub(1),
        col_0: col_1based.saturating_sub(1),
    })
}

pub(super) fn parse_direction(upper: &str) -> Option<Direction> {
    match upper {
        "ABOVE" => Some(Direction::Above),
        "BELOW" => Some(Direction::Below),
        "LEFT" => Some(Direction::Left),
        "RIGHT" => Some(Direction::Right),
        _ => None,
    }
}

pub(super) fn parse_formula_ast(instr: &str) -> Result<(Expr, Option<String>), FormulaError> {
    let (expr_part, picture) = split_formula_instruction(instr)?;
    let tokens = tokenize_expr(expr_part)?;
    let ast = Parser::new(&tokens).parse_root()?;
    Ok((ast, picture))
}

/// Validates that `instr` is a safe, syntactically valid bounded table formula instruction.
#[must_use]
pub fn is_allowed_formula_instruction(instr: &str) -> bool {
    parse_formula_ast(instr).is_ok()
}

pub(super) fn collect_cell_formula_fields(elem: &OoxmlElement, out: &mut Vec<(NodeId, String)>) {
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::Table {
            continue;
        }
        if ce.kind == NodeKind::Paragraph {
            scan_paragraph_formula_fields(ce, out);
        } else if matches!(
            ce.kind,
            NodeKind::ContentControl | NodeKind::ContentControlContent
        ) || (ce.kind == NodeKind::Generic
            && matches!(ce.local_name.as_ref(), "sdt" | "sdtContent"))
        {
            collect_cell_formula_fields(ce, out);
        }
    }
}

pub(super) fn scan_paragraph_formula_fields(para: &OoxmlElement, out: &mut Vec<(NodeId, String)>) {
    let mut stack: Vec<(NodeId, String, bool)> = Vec::new();
    for child in &para.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::FldSimple {
            if let Some(instr) = ce.wml_attr("instr")
                && instr.trim_start().starts_with('=')
            {
                out.push((ce.id, instr.trim().to_owned()));
            }
            continue;
        }
        if ce.kind == NodeKind::Run || (ce.kind == NodeKind::Generic && ce.is_wml("r")) {
            scan_run_for_formula_field(ce, &mut stack, out);
        }
    }
}

pub(super) fn scan_run_for_formula_field(
    run: &OoxmlElement,
    stack: &mut Vec<(NodeId, String, bool)>,
    out: &mut Vec<(NodeId, String)>,
) {
    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::FldChar || ce.is_wml("fldChar") {
            match ce.wml_attr("fldCharType") {
                Some("begin") if stack.len() < MAX_FORMULA_DEPTH => {
                    stack.push((ce.id, String::new(), false));
                }
                Some("separate") => {
                    if let Some(top) = stack.last_mut() {
                        top.2 = true;
                    }
                }
                Some("end") => {
                    if let Some((begin_id, instr, _)) = stack.pop()
                        && instr.trim_start().starts_with('=')
                    {
                        out.push((begin_id, instr.trim().to_owned()));
                    }
                }
                _ => {}
            }
        } else if (ce.kind == NodeKind::InstrText || ce.is_wml("instrText"))
            && let Some(top) = stack.last_mut()
            && !top.2
            && top.1.len() <= MAX_FORMULA_LEN
        {
            for n in &ce.children {
                if let Some(t) = n.as_text() {
                    top.1.push_str(&t.value);
                }
            }
        }
    }
}

pub(super) fn collect_cell_text_into(elem: &OoxmlElement, out: &mut String) {
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::Table {
            continue;
        }
        if ce.kind == NodeKind::Paragraph {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&project_final_paragraph_text(ce));
        } else if matches!(
            ce.kind,
            NodeKind::ContentControl | NodeKind::ContentControlContent
        ) || (ce.kind == NodeKind::Generic
            && matches!(ce.local_name.as_ref(), "sdt" | "sdtContent"))
        {
            collect_cell_text_into(ce, out);
        }
    }
}

pub(crate) fn collect_cell_text(tc: &OoxmlElement) -> String {
    let mut out = String::new();
    collect_cell_text_into(tc, &mut out);
    out
}

/// Extracts all formula fields inside `cell` (`(field_node_id, instruction)`), ignoring nested tables.
#[must_use]
pub fn collect_formula_fields_in_cell(cell: &OoxmlElement) -> Vec<(NodeId, String)> {
    let mut out = Vec::new();
    collect_cell_formula_fields(cell, &mut out);
    out
}

/// Builds a deterministic [`TableFormulaGrid`] from an OOXML `<w:tbl>` element using `TableMatrix`.
#[must_use]
pub fn extract_table_formula_grid(table_elem: &OoxmlElement) -> TableFormulaGrid {
    let Ok(matrix) = TableMatrix::from_table(table_elem) else {
        return TableFormulaGrid::default();
    };
    let num_rows = matrix.rows.len();
    let num_cols = matrix.num_cols;
    if num_rows == 0
        || num_cols == 0
        || num_rows > MAX_TABLE_ROWS_FOR_FORMULA
        || num_cols > MAX_TABLE_COLS_FOR_FORMULA
    {
        return TableFormulaGrid::default();
    }

    let mut cells = Vec::new();
    let mut anchor_to_idx: BTreeMap<NodeId, usize> = BTreeMap::new();
    let mut cell_to_anchor: BTreeMap<NodeId, (usize, usize)> = BTreeMap::new();

    for row in &matrix.rows {
        for placement in &row.cells {
            if placement.anchor_row == placement.row_idx {
                let row_span =
                    matrix.cell_row_span(placement.row_idx, placement.col_start, placement.elem.id);
                let text = collect_cell_text(&placement.elem);
                let fields = collect_formula_fields_in_cell(&placement.elem);
                let formula = fields.into_iter().next().map(|(_, instr)| instr);
                let number_format = formula.as_deref().and_then(extract_formula_picture);
                let idx = cells.len();
                anchor_to_idx.insert(placement.elem.id, idx);
                cell_to_anchor.insert(placement.elem.id, (placement.row_idx, placement.col_start));
                cells.push(TableFormulaCell {
                    cell_id: placement.elem.id,
                    row_0: placement.row_idx,
                    col_0: placement.col_start,
                    col_span: placement.col_span,
                    row_span,
                    text,
                    formula,
                    number_format,
                });
            } else if let Some(&idx) = anchor_to_idx.get(&placement.anchor_cell_id) {
                let anchor = &cells[idx];
                cell_to_anchor.insert(placement.elem.id, (anchor.row_0, anchor.col_0));
            }
        }
    }

    let mut slots = vec![vec![None; num_cols]; num_rows];
    for (r, row_slots) in matrix.slots.iter().enumerate() {
        for (c, slot_opt) in row_slots.iter().enumerate() {
            if let Some(slot) = slot_opt
                && let Some(&idx) = anchor_to_idx.get(&slot.anchor_cell_id)
            {
                slots[r][c] = Some(idx);
            }
        }
    }

    TableFormulaGrid {
        num_rows,
        num_cols,
        cells,
        slots,
        cell_to_anchor,
    }
}

/// Parses plain or currency/grouped/percent numeric cell text; returns `None` for blank/non-numeric text.
#[must_use]
pub fn parse_cell_number(raw: &str) -> Option<f64> {
    let trimmed = raw.trim().trim_matches('\u{00a0}').trim();
    if trimmed.is_empty() {
        return None;
    }
    let (negative_parens, body) = if trimmed.starts_with('(') && trimmed.ends_with(')') {
        (true, trimmed[1..trimmed.len() - 1].trim())
    } else {
        (false, trimmed)
    };
    let (is_percent, body) = match body.strip_suffix('%') {
        Some(b) => (true, b.trim()),
        None => (false, body),
    };
    let (sign, body) = if let Some(rest) = body.strip_prefix('-') {
        (-1.0_f64, rest.trim())
    } else if let Some(rest) = body.strip_prefix('+') {
        (1.0_f64, rest.trim())
    } else {
        (1.0_f64, body)
    };
    let body = body
        .trim_start_matches(['$', '€', '£', '¥'])
        .trim_end_matches(['$', '€', '£', '¥'])
        .trim();
    let (sign, body) = if let Some(rest) = body.strip_prefix('-') {
        (-sign, rest.trim())
    } else {
        (sign, body)
    };
    if body.is_empty()
        || !body
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b',' | b'.'))
    {
        return None;
    }
    let cleaned = strip_valid_grouping_commas(body)?;
    let parsed: f64 = cleaned.parse().ok()?;
    if !parsed.is_finite() {
        return None;
    }
    let mut val = sign * parsed;
    if negative_parens {
        val = -val;
    }
    if is_percent {
        val /= 100.0;
    }
    Some(val)
}

pub(super) fn strip_valid_grouping_commas(body: &str) -> Option<String> {
    if !body.contains(',') {
        return Some(body.to_owned());
    }
    let (int_part, frac_part) = match body.split_once('.') {
        Some((i, f)) => {
            if f.contains(',') || f.contains('.') {
                return None;
            }
            (i, Some(f))
        }
        None => (body, None),
    };
    let groups: Vec<&str> = int_part.split(',').collect();
    if groups.is_empty() || groups[0].is_empty() || groups[0].len() > 3 {
        return None;
    }
    if groups[1..].iter().any(|g| g.len() != 3) {
        return None;
    }
    let mut out = groups.concat();
    if let Some(f) = frac_part {
        out.push('.');
        out.push_str(f);
    }
    Some(out)
}

pub(super) fn reduce_aggregate(func: FormulaFunc, vals: &[f64]) -> Result<f64, FormulaError> {
    let val = match func {
        FormulaFunc::Sum => vals.iter().sum(),
        FormulaFunc::Average => {
            if vals.is_empty() {
                return Err(FormulaError::ZeroDivide);
            }
            vals.iter().sum::<f64>() / (vals.len() as f64)
        }
        FormulaFunc::Count => vals.len() as f64,
        FormulaFunc::Min => vals.iter().copied().reduce(f64::min).unwrap_or(0.0),
        FormulaFunc::Max => vals.iter().copied().reduce(f64::max).unwrap_or(0.0),
        FormulaFunc::Product => {
            if vals.is_empty() {
                0.0
            } else {
                vals.iter().product()
            }
        }
        _ => return Err(FormulaError::Syntax),
    };
    if !val.is_finite() {
        return Err(FormulaError::LimitExceeded);
    }
    Ok(val)
}

pub(super) const fn bool_num(b: bool) -> f64 {
    if b { 1.0 } else { 0.0 }
}

/// Evaluates `formula` in the context of cell `(row, col)` of `grid` and formats the result.
#[must_use]
pub fn evaluate_table_cell_formula(
    grid: &TableFormulaGrid,
    row: usize,
    col: usize,
    formula: &str,
    number_format: Option<&str>,
) -> String {
    let (ast, embedded_pic) = match parse_formula_ast(formula) {
        Ok(parsed) => parsed,
        Err(err) => return err.as_str().to_owned(),
    };
    let effective_fmt = number_format
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("General"))
        .or(embedded_pic.as_deref());

    let mut ctx = EvalContext::new(grid);
    let origin = grid.canonical_origin(row, col).unwrap_or((row, col));
    ctx.visiting.insert(origin);
    let res = ctx.eval_scalar(&ast, origin);
    ctx.visiting.remove(&origin);

    match res {
        Ok(val) => format_formula_number(val, effective_fmt),
        Err(err) => err.as_str().to_owned(),
    }
}

/// Formats `value` using a Word numeric picture (`"#,##0.00"`, `"$#,##0.00"`, `"0%"`) or compact decimal.
#[must_use]
pub fn format_formula_number(value: f64, number_format: Option<&str>) -> String {
    if !value.is_finite() {
        return FormulaError::LimitExceeded.as_str().to_owned();
    }
    let Some(raw_fmt) = number_format
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("General"))
    else {
        return format_compact_decimal(value);
    };

    let sections: Vec<&str> = raw_fmt.split(';').collect();
    let (pattern, use_neg_parens) = if value < 0.0 && sections.len() >= 2 {
        let neg_sec = sections[1].trim();
        (neg_sec, neg_sec.starts_with('(') && neg_sec.ends_with(')'))
    } else if value == 0.0 && sections.len() >= 3 {
        (sections[2].trim(), false)
    } else {
        (sections[0].trim(), false)
    };
    format_with_picture(value, pattern, use_neg_parens, sections.len() < 2)
}

pub(super) fn format_compact_decimal(value: f64) -> String {
    let norm = if value.abs() < 0.5e-6 { 0.0 } else { value };
    let formatted = format!("{norm:.6}");
    let trimmed = if formatted.contains('.') {
        formatted.trim_end_matches('0').trim_end_matches('.')
    } else {
        formatted.as_str()
    };
    if trimmed == "-0" {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub(super) fn format_with_picture(
    value: f64,
    pattern: &str,
    use_neg_parens: bool,
    emit_minus_sign: bool,
) -> String {
    let core_pat = if use_neg_parens && pattern.len() >= 2 {
        &pattern[1..pattern.len() - 1]
    } else {
        pattern
    };
    let is_percent = core_pat.contains('%');
    let scaled = if is_percent { value * 100.0 } else { value };
    if !scaled.is_finite() {
        return FormulaError::LimitExceeded.as_str().to_owned();
    }
    let spec = parse_picture_spec(core_pat);

    let rounded_abs = if scaled.abs() >= 1e16 {
        scaled.abs()
    } else {
        let factor = 10_f64.powi(i32::from(spec.max_frac.min(9)));
        (scaled.abs() * factor).round() / factor
    };
    if !rounded_abs.is_finite() {
        return FormulaError::LimitExceeded.as_str().to_owned();
    }
    let is_neg = scaled < 0.0 && rounded_abs > 0.0;

    let raw = format!("{rounded_abs:.*}", usize::from(spec.max_frac));
    let (raw_int, raw_frac) = raw.split_once('.').unwrap_or((&raw, ""));
    let padded_int = pad_int_digits(raw_int, spec.min_int);
    let grouped_int = match spec.group_sep {
        Some(sep) => insert_grouping_sep(&padded_int, sep),
        None => padded_int,
    };
    let trimmed_frac = trim_frac_digits(raw_frac, spec.min_frac);

    let mut out = String::new();
    if is_neg && use_neg_parens {
        out.push('(');
    } else if is_neg && emit_minus_sign {
        out.push('-');
    }
    out.push_str(&spec.prefix);
    out.push_str(&grouped_int);
    if !trimmed_frac.is_empty() {
        out.push(spec.decimal_sep);
        out.push_str(trimmed_frac);
    }
    out.push_str(&spec.suffix);
    if is_neg && use_neg_parens {
        out.push(')');
    }
    out
}

pub(super) fn is_grouping_tail(left: &str, right: &str) -> bool {
    right == "##0" || (right == "###" && left.ends_with('#'))
}

pub(super) fn body_space_sep(int_pat: &str) -> Option<char> {
    if int_pat.contains('\u{00a0}') {
        Some('\u{00a0}')
    } else if int_pat.contains(' ') {
        Some(' ')
    } else {
        None
    }
}

pub(super) fn split_picture_body(body: &str) -> (&str, &str, Option<char>, char) {
    let last_dot = body.rfind('.');
    let last_comma = body.rfind(',');
    match (last_dot, last_comma) {
        (Some(d), Some(c)) if c > d => (&body[..c], &body[c + 1..], Some('.'), ','),
        (Some(d), Some(_)) => (&body[..d], &body[d + 1..], Some(','), '.'),
        (None, Some(c)) => {
            let (left, right) = (&body[..c], &body[c + 1..]);
            if let Some(sp) = body_space_sep(left) {
                (left, right, Some(sp), ',')
            } else if left.contains(',') || is_grouping_tail(left, right) {
                (body, "", Some(','), '.')
            } else {
                (left, right, None, ',')
            }
        }
        (Some(d), None) => {
            let (left, right) = (&body[..d], &body[d + 1..]);
            if let Some(sp) = body_space_sep(left) {
                (left, right, Some(sp), '.')
            } else if left.contains('.') || is_grouping_tail(left, right) {
                (body, "", Some('.'), ',')
            } else {
                (left, right, None, '.')
            }
        }
        (None, None) => (body, "", body_space_sep(body), '.'),
    }
}

pub(super) fn parse_picture_spec(pat: &str) -> PictureSpec {
    let first_digit = pat.find(['0', '#']);
    let last_digit = pat.rfind(['0', '#']);
    let (Some(start), Some(end)) = (first_digit, last_digit) else {
        return PictureSpec {
            prefix: String::new(),
            suffix: String::new(),
            group_sep: None,
            decimal_sep: '.',
            min_int: 1,
            min_frac: 0,
            max_frac: 2,
        };
    };
    let prefix = pat[..start].replace('\'', "");
    let suffix = pat[end + 1..].replace('\'', "");
    let body = &pat[start..=end];
    let (int_pat, frac_pat, group_sep, decimal_sep) = split_picture_body(body);
    let min_int = int_pat.bytes().filter(|&b| b == b'0').count().min(12) as u8;
    let min_frac = frac_pat.bytes().filter(|&b| b == b'0').count().min(9) as u8;
    let max_frac = frac_pat
        .bytes()
        .filter(|&b| matches!(b, b'0' | b'#'))
        .count()
        .min(9) as u8;
    PictureSpec {
        prefix,
        suffix,
        group_sep,
        decimal_sep,
        min_int: min_int.max(usize::from(max_frac == 0) as u8),
        min_frac,
        max_frac,
    }
}

pub(super) fn pad_int_digits(int_digits: &str, min_int: u8) -> String {
    if min_int == 0 && int_digits == "0" {
        return String::new();
    }
    let min_len = usize::from(min_int);
    if int_digits.len() >= min_len {
        int_digits.to_owned()
    } else {
        let mut s = "0".repeat(min_len - int_digits.len());
        s.push_str(int_digits);
        s
    }
}

pub(super) fn trim_frac_digits(raw_frac: &str, min_frac: u8) -> &str {
    let min_len = usize::from(min_frac);
    let mut end = raw_frac.len();
    while end > min_len && raw_frac.as_bytes().get(end - 1) == Some(&b'0') {
        end -= 1;
    }
    &raw_frac[..end]
}

pub(super) fn insert_grouping_sep(digits: &str, sep: char) -> String {
    let bytes = digits.as_bytes();
    if bytes.len() <= 3 {
        return digits.to_owned();
    }
    let mut out = String::with_capacity(bytes.len() + (bytes.len() / 3) * sep.len_utf8());
    for (idx, &b) in bytes.iter().enumerate() {
        if idx > 0 && (bytes.len() - idx).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(b as char);
    }
    out
}

pub(super) fn floats_equal(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= 1e-12 * a.abs().max(b.abs())
}

/// Returns the grid and canonical `(row, col)` coordinates for `cell_id` inside `tbl`, if present.
pub(crate) fn find_table_and_cell_coords(
    tbl: &OoxmlElement,
    cell_id: NodeId,
) -> Option<(TableFormulaGrid, usize, usize)> {
    let grid = extract_table_formula_grid(tbl);
    let (row, col) = grid.cell_position(cell_id)?;
    Some((grid, row, col))
}
