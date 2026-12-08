//! Bounded OOXML table cell formula parser, evaluator, and Word numeric formatter.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use rocx_contracts::NodeId;

use crate::ops::table::TableMatrix;
use crate::revision_view::project_final_paragraph_text;
use crate::tree::{NodeKind, OoxmlElement};
use crate::xml_util::is_valid_xml_text;

/// Maximum allowed byte length of a formula field instruction.
pub const MAX_FORMULA_LEN: usize = 512;
/// Maximum allowed AST / parenthesized nesting depth in a formula.
pub const MAX_FORMULA_DEPTH: usize = 16;
/// Maximum allowed AST nodes in a parsed formula.
pub const MAX_FORMULA_NODES: usize = 256;
/// Maximum allowed evaluation steps across a single formula resolution.
pub const MAX_FORMULA_STEPS: usize = 4_096;
/// Maximum allowed cells spanned by a rectangular or directional range.
pub const MAX_FORMULA_RANGE_CELLS: usize = 4_096;

const MAX_SWITCH_PICTURE_LEN: usize = 128;
const MAX_TABLE_COLS_FOR_FORMULA: usize = 63;
const MAX_TABLE_ROWS_FOR_FORMULA: usize = 4_096;

/// Deterministic Word-style evaluation and validation errors for table cell formulas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FormulaError {
    /// Malformed formula syntax, unknown function/identifier, or invalid switch.
    Syntax,
    /// Division by zero (`/ 0`, `MOD(x, 0)`, or `AVERAGE` over zero numbers).
    ZeroDivide,
    /// Direct or indirect cell reference cycle (`A1 -> B1 -> A1`).
    CircularRef,
    /// Cell or range coordinates outside the owning table's dimensions.
    OutOfRange,
    /// Formula length, nesting depth, AST node count, step count, or range cap exceeded.
    LimitExceeded,
}

impl FormulaError {
    /// Returns the deterministic Word-compatible display string for this error.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Syntax => "!Syntax Error",
            Self::ZeroDivide => "!Zero Divide",
            Self::CircularRef => "!Circular Ref",
            Self::OutOfRange => "!Out of Range",
            Self::LimitExceeded => "!Limit Exceeded",
        }
    }
}

impl fmt::Display for FormulaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Above,
    Below,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FormulaFunc {
    Sum,
    Average,
    Count,
    Min,
    Max,
    Product,
    Abs,
    Round,
    Int,
    Mod,
    Sign,
    Defined,
    If,
    And,
    Or,
    Not,
    True,
    False,
}

impl FormulaFunc {
    fn from_name(upper: &str) -> Option<Self> {
        match upper {
            "SUM" => Some(Self::Sum),
            "AVERAGE" => Some(Self::Average),
            "COUNT" => Some(Self::Count),
            "MIN" => Some(Self::Min),
            "MAX" => Some(Self::Max),
            "PRODUCT" => Some(Self::Product),
            "ABS" => Some(Self::Abs),
            "ROUND" => Some(Self::Round),
            "INT" => Some(Self::Int),
            "MOD" => Some(Self::Mod),
            "SIGN" => Some(Self::Sign),
            "DEFINED" => Some(Self::Defined),
            "IF" => Some(Self::If),
            "AND" => Some(Self::And),
            "OR" => Some(Self::Or),
            "NOT" => Some(Self::Not),
            "TRUE" => Some(Self::True),
            "FALSE" => Some(Self::False),
            _ => None,
        }
    }

    const fn is_aggregate(self) -> bool {
        matches!(
            self,
            Self::Sum | Self::Average | Self::Count | Self::Min | Self::Max | Self::Product
        )
    }

    const fn accepts_arity(self, count: usize) -> bool {
        match self {
            Self::Sum
            | Self::Average
            | Self::Count
            | Self::Min
            | Self::Max
            | Self::Product
            | Self::And
            | Self::Or => count >= 1,
            Self::Abs | Self::Int | Self::Sign | Self::Defined | Self::Not => count == 1,
            Self::Round | Self::Mod => count == 2,
            Self::If => count == 3,
            Self::True | Self::False => count == 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CellCoord {
    row_0: usize,
    col_0: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnaryOp {
    Plus,
    Minus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone)]
enum Expr {
    Number(f64),
    Bool(bool),
    Cell(CellCoord),
    Range(CellCoord, CellCoord),
    Direction(Direction),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Call {
        func: FormulaFunc,
        args: Vec<Expr>,
    },
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Ident(String),
    LParen,
    RParen,
    Comma,
    Colon,
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

fn tokenize_switch_args(rest: &str) -> Result<Vec<String>, FormulaError> {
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

fn read_quoted_switch_token(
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

fn read_bare_switch_token(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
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

fn parse_formula_switches(switch_part: &str) -> Result<Option<String>, FormulaError> {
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
fn split_formula_instruction(instr: &str) -> Result<(&str, Option<String>), FormulaError> {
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

fn lex_number(bytes: &[u8], pos: &mut usize) -> Result<Token, FormulaError> {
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

fn lex_ident(bytes: &[u8], pos: &mut usize) -> Result<Token, FormulaError> {
    let start = *pos;
    while *pos < bytes.len() && (bytes[*pos].is_ascii_alphanumeric() || bytes[*pos] == b'_') {
        *pos += 1;
    }
    let slice = std::str::from_utf8(&bytes[start..*pos]).map_err(|_| FormulaError::Syntax)?;
    Ok(Token::Ident(slice.to_owned()))
}

fn lex_operator(bytes: &[u8], pos: &mut usize) -> Result<Token, FormulaError> {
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

fn tokenize_expr(expr_part: &str) -> Result<Vec<Token>, FormulaError> {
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

fn parse_cell_coord(ident: &str) -> Option<CellCoord> {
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

fn parse_direction(upper: &str) -> Option<Direction> {
    match upper {
        "ABOVE" => Some(Direction::Above),
        "BELOW" => Some(Direction::Below),
        "LEFT" => Some(Direction::Left),
        "RIGHT" => Some(Direction::Right),
        _ => None,
    }
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    nodes: usize,
}

impl<'a> Parser<'a> {
    const fn new(tokens: &'a [Token]) -> Self {
        Self {
            tokens,
            pos: 0,
            nodes: 0,
        }
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn bump_node(&mut self) -> Result<(), FormulaError> {
        self.nodes += 1;
        if self.nodes > MAX_FORMULA_NODES {
            Err(FormulaError::LimitExceeded)
        } else {
            Ok(())
        }
    }

    fn parse_root(mut self) -> Result<Expr, FormulaError> {
        let expr = self.parse_comparison(0)?;
        if self.pos < self.tokens.len() {
            return Err(FormulaError::Syntax);
        }
        if matches!(expr, Expr::Range(_, _) | Expr::Direction(_)) {
            return Err(FormulaError::Syntax);
        }
        Ok(expr)
    }

    fn parse_comparison(&mut self, depth: usize) -> Result<Expr, FormulaError> {
        let mut lhs = self.parse_add(depth)?;
        while let Some(op) = self.peek().and_then(|t| match t {
            Token::Eq => Some(BinaryOp::Eq),
            Token::Ne => Some(BinaryOp::Ne),
            Token::Lt => Some(BinaryOp::Lt),
            Token::Le => Some(BinaryOp::Le),
            Token::Gt => Some(BinaryOp::Gt),
            Token::Ge => Some(BinaryOp::Ge),
            _ => None,
        }) {
            self.pos += 1;
            let rhs = self.parse_add(depth)?;
            self.require_scalar_operands(&lhs, &rhs)?;
            self.bump_node()?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_add(&mut self, depth: usize) -> Result<Expr, FormulaError> {
        let mut lhs = self.parse_mul(depth)?;
        while let Some(op) = self.peek().and_then(|t| match t {
            Token::Plus => Some(BinaryOp::Add),
            Token::Minus => Some(BinaryOp::Sub),
            _ => None,
        }) {
            self.pos += 1;
            let rhs = self.parse_mul(depth)?;
            self.require_scalar_operands(&lhs, &rhs)?;
            self.bump_node()?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self, depth: usize) -> Result<Expr, FormulaError> {
        let mut lhs = self.parse_power(depth)?;
        while let Some(op) = self.peek().and_then(|t| match t {
            Token::Star => Some(BinaryOp::Mul),
            Token::Slash => Some(BinaryOp::Div),
            _ => None,
        }) {
            self.pos += 1;
            let rhs = self.parse_power(depth)?;
            self.require_scalar_operands(&lhs, &rhs)?;
            self.bump_node()?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_power(&mut self, depth: usize) -> Result<Expr, FormulaError> {
        let mut items = vec![self.parse_unary(depth)?];
        while self.peek() == Some(&Token::Caret) {
            self.pos += 1;
            items.push(self.parse_unary(depth)?);
            if depth + items.len() - 1 > MAX_FORMULA_DEPTH {
                return Err(FormulaError::LimitExceeded);
            }
        }
        let mut rhs = items.pop().ok_or(FormulaError::Syntax)?;
        while let Some(lhs) = items.pop() {
            self.require_scalar_operands(&lhs, &rhs)?;
            self.bump_node()?;
            rhs = Expr::Binary {
                op: BinaryOp::Pow,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(rhs)
    }

    fn parse_unary(&mut self, depth: usize) -> Result<Expr, FormulaError> {
        let mut ops = Vec::new();
        while let Some(op) = self.peek().and_then(|t| match t {
            Token::Plus => Some(UnaryOp::Plus),
            Token::Minus => Some(UnaryOp::Minus),
            _ => None,
        }) {
            self.pos += 1;
            ops.push(op);
            if depth + ops.len() > MAX_FORMULA_DEPTH {
                return Err(FormulaError::LimitExceeded);
            }
        }
        let mut expr = self.parse_primary(depth + ops.len())?;
        if !ops.is_empty() && matches!(expr, Expr::Range(_, _) | Expr::Direction(_)) {
            return Err(FormulaError::Syntax);
        }
        for op in ops.into_iter().rev() {
            self.bump_node()?;
            expr = Expr::Unary {
                op,
                expr: Box::new(expr),
            };
        }
        Ok(expr)
    }

    fn parse_primary(&mut self, depth: usize) -> Result<Expr, FormulaError> {
        let tok = self.peek().cloned().ok_or(FormulaError::Syntax)?;
        match tok {
            Token::Number(n) => {
                self.pos += 1;
                self.bump_node()?;
                Ok(Expr::Number(n))
            }
            Token::LParen => {
                if depth + 1 > MAX_FORMULA_DEPTH {
                    return Err(FormulaError::LimitExceeded);
                }
                self.pos += 1;
                let inner = self.parse_comparison(depth + 1)?;
                if self.peek() != Some(&Token::RParen) {
                    return Err(FormulaError::Syntax);
                }
                self.pos += 1;
                if matches!(inner, Expr::Range(_, _) | Expr::Direction(_)) {
                    return Err(FormulaError::Syntax);
                }
                Ok(inner)
            }
            Token::Ident(name) => self.parse_ident_expr(&name, depth),
            _ => Err(FormulaError::Syntax),
        }
    }

    fn parse_ident_expr(&mut self, name: &str, depth: usize) -> Result<Expr, FormulaError> {
        self.pos += 1;
        let upper = name.to_ascii_uppercase();
        if self.peek() == Some(&Token::LParen) {
            return self.parse_call(&upper, depth);
        }
        self.bump_node()?;
        if upper == "TRUE" {
            return Ok(Expr::Bool(true));
        }
        if upper == "FALSE" {
            return Ok(Expr::Bool(false));
        }
        if let Some(dir) = parse_direction(&upper) {
            return Ok(Expr::Direction(dir));
        }
        if let Some(c1) = parse_cell_coord(&upper) {
            if self.peek() == Some(&Token::Colon) {
                self.pos += 1;
                let Some(Token::Ident(rhs_name)) = self.peek().cloned() else {
                    return Err(FormulaError::Syntax);
                };
                self.pos += 1;
                let c2 =
                    parse_cell_coord(&rhs_name.to_ascii_uppercase()).ok_or(FormulaError::Syntax)?;
                return Ok(Expr::Range(c1, c2));
            }
            return Ok(Expr::Cell(c1));
        }
        Err(FormulaError::Syntax)
    }

    fn parse_call(&mut self, upper: &str, depth: usize) -> Result<Expr, FormulaError> {
        let func = FormulaFunc::from_name(upper).ok_or(FormulaError::Syntax)?;
        if depth + 1 > MAX_FORMULA_DEPTH {
            return Err(FormulaError::LimitExceeded);
        }
        self.pos += 1; // consume '('
        let mut args = Vec::new();
        if self.peek() != Some(&Token::RParen) {
            loop {
                let arg = self.parse_comparison(depth + 1)?;
                if !func.is_aggregate() && matches!(arg, Expr::Range(_, _) | Expr::Direction(_)) {
                    return Err(FormulaError::Syntax);
                }
                args.push(arg);
                match self.peek() {
                    Some(Token::Comma) => self.pos += 1,
                    Some(Token::RParen) => break,
                    _ => return Err(FormulaError::Syntax),
                }
            }
        }
        self.pos += 1; // consume ')'
        if !func.accepts_arity(args.len()) {
            return Err(FormulaError::Syntax);
        }
        self.bump_node()?;
        Ok(Expr::Call { func, args })
    }

    fn require_scalar_operands(&self, lhs: &Expr, rhs: &Expr) -> Result<(), FormulaError> {
        if matches!(lhs, Expr::Range(_, _) | Expr::Direction(_))
            || matches!(rhs, Expr::Range(_, _) | Expr::Direction(_))
        {
            Err(FormulaError::Syntax)
        } else {
            Ok(())
        }
    }
}

fn parse_formula_ast(instr: &str) -> Result<(Expr, Option<String>), FormulaError> {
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

/// Canonical cell extracted from `<w:tbl>` with merged span coordinates and optional formula.
#[derive(Debug, Clone)]
pub struct TableFormulaCell {
    /// Canonical anchor `<w:tc>` [`NodeId`].
    pub cell_id: NodeId,
    /// Zero-based anchor row index.
    pub row_0: usize,
    /// Zero-based anchor column index.
    pub col_0: usize,
    /// Horizontal `gridSpan`.
    pub col_span: usize,
    /// Vertical `vMerge` span in rows.
    pub row_span: usize,
    /// Projected final text across direct paragraphs in the cell.
    pub text: String,
    /// First `=` formula field instruction inside the cell, if present.
    pub formula: Option<String>,
    /// Extracted `\# "..."` picture on `formula`, if present.
    pub number_format: Option<String>,
}

/// Extracted deterministic table grid for formula evaluation and cycle checking.
#[derive(Debug, Clone, Default)]
pub struct TableFormulaGrid {
    /// Number of rows in the table.
    pub num_rows: usize,
    /// Number of columns in the table grid.
    pub num_cols: usize,
    cells: Vec<TableFormulaCell>,
    slots: Vec<Vec<Option<usize>>>,
    cell_to_anchor: BTreeMap<NodeId, (usize, usize)>,
}

impl TableFormulaGrid {
    /// Returns the canonical `(row_0, col_0)` anchor position for `cell_id`.
    #[must_use]
    pub fn cell_position(&self, cell_id: NodeId) -> Option<(usize, usize)> {
        self.cell_to_anchor.get(&cell_id).copied()
    }

    /// Returns `(formula_instruction, optional_number_format)` for cell `(row, col)`.
    #[must_use]
    pub fn cell_formula(&self, row: usize, col: usize) -> Option<(&str, Option<&str>)> {
        let cell = self.anchor_cell_at(row, col)?;
        let f = cell.formula.as_deref()?;
        Some((f, cell.number_format.as_deref()))
    }

    /// Returns the projected text of the cell occupying `(row, col)`, if present.
    #[must_use]
    pub fn cell_text(&self, row: usize, col: usize) -> Option<&str> {
        self.anchor_cell_at(row, col).map(|c| c.text.as_str())
    }

    /// Suggests `"=SUM(ABOVE)"` when contiguous cells above `(row, col)` contain numbers/formulas,
    /// otherwise `"=SUM(LEFT)"`.
    #[must_use]
    pub fn suggest_default_formula(&self, row: usize, col: usize) -> &'static str {
        let Some((anchor_r, anchor_c)) = self.canonical_origin(row, col) else {
            return "=SUM(LEFT)";
        };
        if anchor_r > 0
            && let Some(above) = self.anchor_cell_at(anchor_r - 1, anchor_c)
            && (above.formula.is_some() || parse_cell_number(&above.text).is_some())
        {
            return "=SUM(ABOVE)";
        }
        "=SUM(LEFT)"
    }

    fn anchor_cell_at(&self, row: usize, col: usize) -> Option<&TableFormulaCell> {
        let idx = (*self.slots.get(row)?.get(col)?)?;
        self.cells.get(idx)
    }

    fn canonical_origin(&self, row: usize, col: usize) -> Option<(usize, usize)> {
        if row >= self.num_rows || col >= self.num_cols {
            return None;
        }
        match self.anchor_cell_at(row, col) {
            Some(c) => Some((c.row_0, c.col_0)),
            None => Some((row, col)),
        }
    }
}

fn collect_cell_formula_fields(elem: &OoxmlElement, out: &mut Vec<(NodeId, String)>) {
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

fn scan_paragraph_formula_fields(para: &OoxmlElement, out: &mut Vec<(NodeId, String)>) {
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

fn scan_run_for_formula_field(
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

fn collect_cell_text_into(elem: &OoxmlElement, out: &mut String) {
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

fn strip_valid_grouping_commas(body: &str) -> Option<String> {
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

struct EvalContext<'a> {
    grid: &'a TableFormulaGrid,
    visiting: BTreeSet<(usize, usize)>,
    memo: BTreeMap<(usize, usize), Option<f64>>,
    steps: usize,
}

impl<'a> EvalContext<'a> {
    fn new(grid: &'a TableFormulaGrid) -> Self {
        Self {
            grid,
            visiting: BTreeSet::new(),
            memo: BTreeMap::new(),
            steps: 0,
        }
    }

    fn tick(&mut self) -> Result<(), FormulaError> {
        self.steps += 1;
        if self.steps > MAX_FORMULA_STEPS {
            Err(FormulaError::LimitExceeded)
        } else {
            Ok(())
        }
    }

    fn eval_scalar(&mut self, expr: &Expr, origin: (usize, usize)) -> Result<f64, FormulaError> {
        self.tick()?;
        match expr {
            Expr::Number(n) => Ok(*n),
            Expr::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
            Expr::Cell(c) => Ok(self.eval_cell_coord(*c)?.unwrap_or(0.0)),
            Expr::Unary { op, expr } => {
                let v = self.eval_scalar(expr, origin)?;
                Ok(match op {
                    UnaryOp::Plus => v,
                    UnaryOp::Minus => -v,
                })
            }
            Expr::Binary { op, lhs, rhs } => self.eval_binary(*op, lhs, rhs, origin),
            Expr::Call { func, args } => self.eval_func(*func, args, origin),
            Expr::Range(_, _) | Expr::Direction(_) => Err(FormulaError::Syntax),
        }
    }

    fn eval_binary(
        &mut self,
        op: BinaryOp,
        lhs: &Expr,
        rhs: &Expr,
        origin: (usize, usize),
    ) -> Result<f64, FormulaError> {
        let a = self.eval_scalar(lhs, origin)?;
        let b = self.eval_scalar(rhs, origin)?;
        let res = match op {
            BinaryOp::Add => a + b,
            BinaryOp::Sub => a - b,
            BinaryOp::Mul => a * b,
            BinaryOp::Div => {
                if b == 0.0 {
                    return Err(FormulaError::ZeroDivide);
                }
                a / b
            }
            BinaryOp::Pow => {
                if a == 0.0 && b < 0.0 {
                    return Err(FormulaError::ZeroDivide);
                }
                a.powf(b)
            }
            BinaryOp::Eq => bool_num(floats_equal(a, b)),
            BinaryOp::Ne => bool_num(!floats_equal(a, b)),
            BinaryOp::Lt => bool_num(a < b),
            BinaryOp::Le => bool_num(a <= b),
            BinaryOp::Gt => bool_num(a > b),
            BinaryOp::Ge => bool_num(a >= b),
        };
        if !res.is_finite() {
            return Err(FormulaError::LimitExceeded);
        }
        Ok(res)
    }

    fn eval_func(
        &mut self,
        func: FormulaFunc,
        args: &[Expr],
        origin: (usize, usize),
    ) -> Result<f64, FormulaError> {
        if func.is_aggregate() {
            return self.eval_aggregate(func, args, origin);
        }
        match func {
            FormulaFunc::Abs => Ok(self.eval_scalar(&args[0], origin)?.abs()),
            FormulaFunc::Int => Ok(self.eval_scalar(&args[0], origin)?.floor()),
            FormulaFunc::Sign => {
                let v = self.eval_scalar(&args[0], origin)?;
                Ok(if v > 0.0 {
                    1.0
                } else if v < 0.0 {
                    -1.0
                } else {
                    0.0
                })
            }
            FormulaFunc::Round => self.eval_round(&args[0], &args[1], origin),
            FormulaFunc::Mod => self.eval_mod(&args[0], &args[1], origin),
            FormulaFunc::Defined => match self.eval_scalar(&args[0], origin) {
                Ok(_) => Ok(1.0),
                Err(FormulaError::OutOfRange | FormulaError::ZeroDivide) => Ok(0.0),
                Err(err) => Err(err),
            },
            FormulaFunc::If => {
                let cond = self.eval_scalar(&args[0], origin)?;
                if cond != 0.0 {
                    self.eval_scalar(&args[1], origin)
                } else {
                    self.eval_scalar(&args[2], origin)
                }
            }
            FormulaFunc::And => self.eval_logic_all(args, origin),
            FormulaFunc::Or => self.eval_logic_any(args, origin),
            FormulaFunc::Not => Ok(bool_num(self.eval_scalar(&args[0], origin)? == 0.0)),
            FormulaFunc::True => Ok(1.0),
            FormulaFunc::False => Ok(0.0),
            _ => Err(FormulaError::Syntax),
        }
    }

    fn eval_round(
        &mut self,
        val_expr: &Expr,
        digits_expr: &Expr,
        origin: (usize, usize),
    ) -> Result<f64, FormulaError> {
        let val = self.eval_scalar(val_expr, origin)?;
        let digits_f = self.eval_scalar(digits_expr, origin)?.trunc();
        let digits = digits_f.clamp(-300.0, 300.0) as i32;
        let res = if digits >= 0 {
            let factor = 10_f64.powi(digits);
            (val * factor).round() / factor
        } else {
            let factor = 10_f64.powi(-digits);
            (val / factor).round() * factor
        };
        if !res.is_finite() {
            return Err(FormulaError::LimitExceeded);
        }
        Ok(res)
    }

    fn eval_mod(
        &mut self,
        x_expr: &Expr,
        y_expr: &Expr,
        origin: (usize, usize),
    ) -> Result<f64, FormulaError> {
        let x = self.eval_scalar(x_expr, origin)?;
        let y = self.eval_scalar(y_expr, origin)?;
        if y == 0.0 {
            return Err(FormulaError::ZeroDivide);
        }
        let res = x - y * (x / y).floor();
        if !res.is_finite() {
            return Err(FormulaError::LimitExceeded);
        }
        Ok(res)
    }

    fn eval_logic_all(
        &mut self,
        args: &[Expr],
        origin: (usize, usize),
    ) -> Result<f64, FormulaError> {
        let mut all_true = true;
        for arg in args {
            if self.eval_scalar(arg, origin)? == 0.0 {
                all_true = false;
            }
        }
        Ok(bool_num(all_true))
    }

    fn eval_logic_any(
        &mut self,
        args: &[Expr],
        origin: (usize, usize),
    ) -> Result<f64, FormulaError> {
        let mut any_true = false;
        for arg in args {
            if self.eval_scalar(arg, origin)? != 0.0 {
                any_true = true;
            }
        }
        Ok(bool_num(any_true))
    }

    fn eval_aggregate(
        &mut self,
        func: FormulaFunc,
        args: &[Expr],
        origin: (usize, usize),
    ) -> Result<f64, FormulaError> {
        let mut vals = Vec::new();
        for arg in args {
            match arg {
                Expr::Direction(dir) => self.collect_directional(*dir, origin, &mut vals)?,
                Expr::Range(c1, c2) => self.collect_rect(*c1, *c2, &mut vals)?,
                Expr::Cell(c) => {
                    if let Some(n) = self.eval_cell_coord(*c)? {
                        vals.push(n);
                    }
                }
                other => vals.push(self.eval_scalar(other, origin)?),
            }
        }
        reduce_aggregate(func, &vals)
    }

    fn collect_directional(
        &mut self,
        dir: Direction,
        origin: (usize, usize),
        out: &mut Vec<f64>,
    ) -> Result<(), FormulaError> {
        let (orig_r, orig_c) = origin;
        if orig_r >= self.grid.num_rows || orig_c >= self.grid.num_cols {
            return Err(FormulaError::OutOfRange);
        }
        let (row_span, col_span) = self
            .grid
            .anchor_cell_at(orig_r, orig_c)
            .map_or((1, 1), |c| (c.row_span, c.col_span));
        let mut seen_anchors = BTreeSet::new();
        if let Some(c) = self.grid.anchor_cell_at(orig_r, orig_c) {
            seen_anchors.insert(c.cell_id);
        }
        match dir {
            Direction::Above => {
                for r in (0..orig_r).rev() {
                    if !self.visit_directional_slot(r, orig_c, &mut seen_anchors, out)? {
                        break;
                    }
                }
            }
            Direction::Below => {
                for r in orig_r.saturating_add(row_span)..self.grid.num_rows {
                    if !self.visit_directional_slot(r, orig_c, &mut seen_anchors, out)? {
                        break;
                    }
                }
            }
            Direction::Left => {
                for c in (0..orig_c).rev() {
                    if !self.visit_directional_slot(orig_r, c, &mut seen_anchors, out)? {
                        break;
                    }
                }
            }
            Direction::Right => {
                for c in orig_c.saturating_add(col_span)..self.grid.num_cols {
                    if !self.visit_directional_slot(orig_r, c, &mut seen_anchors, out)? {
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    fn visit_directional_slot(
        &mut self,
        r: usize,
        c: usize,
        seen_anchors: &mut BTreeSet<NodeId>,
        out: &mut Vec<f64>,
    ) -> Result<bool, FormulaError> {
        self.tick()?;
        if seen_anchors.len() >= MAX_FORMULA_RANGE_CELLS {
            return Err(FormulaError::LimitExceeded);
        }
        let Some(cell) = self.grid.anchor_cell_at(r, c) else {
            return Ok(false);
        };
        if !seen_anchors.insert(cell.cell_id) {
            // Same merged anchor spanning multiple slots: keep scanning without double counting.
            return Ok(true);
        }
        match self.eval_anchor_cell(cell)? {
            Some(v) => {
                out.push(v);
                Ok(true)
            }
            None => Ok(false),
        }
    }

    fn collect_rect(
        &mut self,
        c1: CellCoord,
        c2: CellCoord,
        out: &mut Vec<f64>,
    ) -> Result<(), FormulaError> {
        let r_start = c1.row_0.min(c2.row_0);
        let r_end = c1.row_0.max(c2.row_0);
        let col_start = c1.col_0.min(c2.col_0);
        let col_end = c1.col_0.max(c2.col_0);
        let cell_count = (r_end - r_start + 1).saturating_mul(col_end - col_start + 1);
        if cell_count > MAX_FORMULA_RANGE_CELLS {
            return Err(FormulaError::LimitExceeded);
        }
        if r_end >= self.grid.num_rows || col_end >= self.grid.num_cols {
            return Err(FormulaError::OutOfRange);
        }
        let mut seen_anchors = BTreeSet::new();
        for r in r_start..=r_end {
            for c in col_start..=col_end {
                self.tick()?;
                let Some(cell) = self.grid.anchor_cell_at(r, c) else {
                    continue;
                };
                if !seen_anchors.insert(cell.cell_id) {
                    continue;
                }
                if let Some(v) = self.eval_anchor_cell(cell)? {
                    out.push(v);
                }
            }
        }
        Ok(())
    }

    fn eval_cell_coord(&mut self, coord: CellCoord) -> Result<Option<f64>, FormulaError> {
        if coord.row_0 >= self.grid.num_rows || coord.col_0 >= self.grid.num_cols {
            return Err(FormulaError::OutOfRange);
        }
        let Some(cell) = self.grid.anchor_cell_at(coord.row_0, coord.col_0) else {
            return Ok(None);
        };
        self.eval_anchor_cell(cell)
    }

    fn eval_anchor_cell(&mut self, cell: &TableFormulaCell) -> Result<Option<f64>, FormulaError> {
        let key = (cell.row_0, cell.col_0);
        if self.visiting.contains(&key) {
            return Err(FormulaError::CircularRef);
        }
        if let Some(cached) = self.memo.get(&key) {
            return Ok(*cached);
        }
        let Some(ref instr) = cell.formula else {
            let num = parse_cell_number(&cell.text);
            self.memo.insert(key, num);
            return Ok(num);
        };
        let (ast, _) = parse_formula_ast(instr)?;
        self.visiting.insert(key);
        let res = self.eval_scalar(&ast, key);
        self.visiting.remove(&key);
        let val = res?;
        self.memo.insert(key, Some(val));
        Ok(Some(val))
    }
}

fn reduce_aggregate(func: FormulaFunc, vals: &[f64]) -> Result<f64, FormulaError> {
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

const fn bool_num(b: bool) -> f64 {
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

fn format_compact_decimal(value: f64) -> String {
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

fn format_with_picture(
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

struct PictureSpec {
    prefix: String,
    suffix: String,
    group_sep: Option<char>,
    decimal_sep: char,
    min_int: u8,
    min_frac: u8,
    max_frac: u8,
}

fn is_grouping_tail(left: &str, right: &str) -> bool {
    right == "##0" || (right == "###" && left.ends_with('#'))
}

fn body_space_sep(int_pat: &str) -> Option<char> {
    if int_pat.contains('\u{00a0}') {
        Some('\u{00a0}')
    } else if int_pat.contains(' ') {
        Some(' ')
    } else {
        None
    }
}

fn split_picture_body(body: &str) -> (&str, &str, Option<char>, char) {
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

fn parse_picture_spec(pat: &str) -> PictureSpec {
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

fn pad_int_digits(int_digits: &str, min_int: u8) -> String {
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

fn trim_frac_digits(raw_frac: &str, min_frac: u8) -> &str {
    let min_len = usize::from(min_frac);
    let mut end = raw_frac.len();
    while end > min_len && raw_frac.as_bytes().get(end - 1) == Some(&b'0') {
        end -= 1;
    }
    &raw_frac[..end]
}

fn insert_grouping_sep(digits: &str, sep: char) -> String {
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

fn floats_equal(a: f64, b: f64) -> bool {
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

#[cfg(test)]
mod tests {
    use rocx_contracts::{PartId, ResourceLimits};

    use crate::errors::WarningCollector;
    use crate::namespaces::WML_NS;
    use crate::opc::CONTENT_TYPE_DOCUMENT_MAIN;
    use crate::tree::{OoxmlElement, build_ooxml_part};
    use crate::xml::read_xml_bounded;

    use super::{
        TableFormulaGrid, evaluate_table_cell_formula, extract_formula_picture,
        extract_table_formula_grid, format_formula_number, is_allowed_formula_instruction,
        parse_cell_number, strip_formula_picture,
    };

    fn grid_from_tbl_xml(tbl_inner: &str) -> TableFormulaGrid {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:tbl>{tbl_inner}</w:tbl></w:body></w:document>"#
        );
        let raw = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
        let mut warnings = WarningCollector::new(100);
        let part = build_ooxml_part(
            PartId::new("word/document.xml").expect("part id"),
            CONTENT_TYPE_DOCUMENT_MAIN,
            &raw,
            &mut warnings,
        )
        .expect("build part");
        let tbl: &OoxmlElement = part.root.children[0].as_element().expect("body").children[0]
            .as_element()
            .expect("tbl");
        extract_table_formula_grid(tbl)
    }

    #[test]
    fn format_with_picture_handles_large_finite_and_percent_overflow() {
        let grid = grid_from_tbl_xml(
            r#"<w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
               <w:tr><w:tc><w:p/></w:tc></w:tr>"#,
        );

        let pct = evaluate_table_cell_formula(&grid, 0, 0, "=1e307", Some("0%"));
        assert_eq!(pct, "!Limit Exceeded");

        let grouped = evaluate_table_cell_formula(&grid, 0, 0, "=1e307", Some("#,##0.00"));
        assert!(
            !grouped.contains("inf") && !grouped.starts_with('!'),
            "expected finite formatted number, got `{grouped}`"
        );
        assert!(grouped.contains(',') && grouped.ends_with(".00"));

        let neg_parens = format_formula_number(-1e307, Some("$#,##0.00;($#,##0.00)"));
        assert!(
            !neg_parens.contains("inf")
                && neg_parens.starts_with("($")
                && neg_parens.ends_with(".00)"),
            "expected finite parenthesized currency, got `{neg_parens}`"
        );

        assert_eq!(
            format_formula_number(f64::MAX, Some("0%")),
            "!Limit Exceeded"
        );
        assert_eq!(
            format_formula_number(f64::INFINITY, Some("#,##0.00")),
            "!Limit Exceeded"
        );
        assert_eq!(format_formula_number(f64::NAN, None), "!Limit Exceeded");
        assert_eq!(
            format_formula_number(1e16, Some("#,##0.00")),
            "10,000,000,000,000,000.00"
        );
    }

    #[test]
    fn below_and_right_directional_ranges_across_merged_spans() {
        let grid = grid_from_tbl_xml(
            r#"<w:tblGrid>
                <w:gridCol w:w="1500"/>
                <w:gridCol w:w="1500"/>
                <w:gridCol w:w="1500"/>
                <w:gridCol w:w="1500"/>
                <w:gridCol w:w="1500"/>
            </w:tblGrid>
            <w:tr>
                <w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p/></w:tc>
                <w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>15</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>25</w:t></w:r></w:p></w:tc>
            </w:tr>
            <w:tr>
                <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>12</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>4</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>text</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>99</w:t></w:r></w:p></w:tc>
                <w:tc><w:p/></w:tc>
            </w:tr>
            <w:tr>
                <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                <w:tc><w:p><w:r><w:t>6</w:t></w:r></w:p></w:tc>
                <w:tc><w:p/></w:tc>
                <w:tc><w:p/></w:tc>
                <w:tc><w:p/></w:tc>
            </w:tr>
            <w:tr>
                <w:tc><w:p><w:r><w:t>8</w:t></w:r></w:p></w:tc>
                <w:tc><w:p/></w:tc>
                <w:tc><w:p/></w:tc>
                <w:tc><w:p/></w:tc>
                <w:tc><w:p/></w:tc>
            </w:tr>"#,
        );

        assert_eq!(
            evaluate_table_cell_formula(&grid, 0, 0, "=SUM(RIGHT)", None),
            "40"
        );
        assert_eq!(
            evaluate_table_cell_formula(&grid, 0, 0, "=SUM(BELOW)", None),
            "20"
        );
        assert_eq!(
            evaluate_table_cell_formula(&grid, 1, 1, "=SUM(RIGHT)", None),
            "0"
        );
        assert_eq!(
            evaluate_table_cell_formula(&grid, 3, 1, "=SUM(ABOVE)", None),
            "10"
        );
        assert_eq!(grid.suggest_default_formula(3, 1), "=SUM(ABOVE)");
        assert_eq!(grid.suggest_default_formula(0, 0), "=SUM(LEFT)");
        assert_eq!(grid.suggest_default_formula(99, 99), "=SUM(LEFT)");
    }

    #[test]
    fn power_comparisons_round_mod_and_logical_functions() {
        let grid = grid_from_tbl_xml(
            r#"<w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
               <w:tr>
                   <w:tc><w:p><w:r><w:t>Header</w:t></w:r></w:p></w:tc>
                   <w:tc><w:p/></w:tc>
               </w:tr>
               <w:tr>
                   <w:tc><w:p><w:r><w:t>10</w:t></w:r></w:p></w:tc>
                   <w:tc><w:p/></w:tc>
               </w:tr>"#,
        );

        for (formula, expected) in [
            ("=2^3", "8"),
            ("=2^3^2", "512"),
            ("=4^0.5", "2"),
            ("=0^-1", "!Zero Divide"),
            ("=1e200^2", "!Limit Exceeded"),
            ("=1 < 2", "1"),
            ("=2 < 2", "0"),
            ("=2 <= 2", "1"),
            ("=3 <= 2", "0"),
            ("=3 > 2", "1"),
            ("=2 > 2", "0"),
            ("=2 >= 2", "1"),
            ("=1 >= 2", "0"),
            ("=1 != 2", "1"),
            ("=2 != 2", "0"),
            ("=1 <> 2", "1"),
            ("=2 = 2", "1"),
            ("=TRUE", "1"),
            ("=TRUE()", "1"),
            ("=FALSE", "0"),
            ("=FALSE()", "0"),
            ("=IF(TRUE, 7, 9)", "7"),
            ("=IF(TRUE(), 7, 9)", "7"),
            ("=IF(FALSE(), 7, 9)", "9"),
            ("=ROUND(1234.56, -2)", "1200"),
            ("=ROUND(1250, -2)", "1300"),
            ("=ROUND(1234, -1)", "1230"),
            ("=ROUND(1e307, 2)", "!Limit Exceeded"),
            ("=MOD(10, 0)", "!Zero Divide"),
            ("=MOD(-10, 3)", "2"),
            ("=DEFINED(Z99)", "0"),
            ("=DEFINED(1/0)", "0"),
            ("=DEFINED(A2)", "1"),
            ("=+5 + --2", "7"),
            ("=1e-3 * 1000 + .5", "1.5"),
        ] {
            assert_eq!(
                evaluate_table_cell_formula(&grid, 1, 1, formula, None),
                expected,
                "formula `{formula}`"
            );
        }
    }

    #[test]
    fn average_and_aggregates_over_empty_or_non_numeric_ranges() {
        let grid = grid_from_tbl_xml(
            r#"<w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
               <w:tr>
                   <w:tc><w:p><w:r><w:t>Header</w:t></w:r></w:p></w:tc>
                   <w:tc><w:p/></w:tc>
               </w:tr>
               <w:tr>
                   <w:tc><w:p/></w:tc>
                   <w:tc><w:p/></w:tc>
               </w:tr>"#,
        );

        assert_eq!(
            evaluate_table_cell_formula(&grid, 1, 1, "=AVERAGE(A1:A1)", None),
            "!Zero Divide"
        );
        assert_eq!(
            evaluate_table_cell_formula(&grid, 1, 1, "=AVERAGE(B1:B1)", None),
            "!Zero Divide"
        );
        assert_eq!(
            evaluate_table_cell_formula(&grid, 1, 1, "=MIN(A1:B1)", None),
            "0"
        );
        assert_eq!(
            evaluate_table_cell_formula(&grid, 1, 1, "=MAX(A1:B1)", None),
            "0"
        );
        assert_eq!(
            evaluate_table_cell_formula(&grid, 1, 1, "=PRODUCT(A1:B1)", None),
            "0"
        );
        assert_eq!(
            evaluate_table_cell_formula(&grid, 1, 1, "=COUNT(A1:B1)", None),
            "0"
        );
    }

    #[test]
    fn runtime_step_limit_exhaustion_returns_limit_exceeded() {
        let mut rows = String::from(r#"<w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>"#);
        for _ in 0..999 {
            rows.push_str(r#"<w:tr><w:tc><w:p><w:r><w:t>1</w:t></w:r></w:p></w:tc></w:tr>"#);
        }
        rows.push_str(r#"<w:tr><w:tc><w:p/></w:tc></w:tr>"#);
        let grid = grid_from_tbl_xml(&rows);
        assert_eq!(
            evaluate_table_cell_formula(&grid, 999, 0, "=SUM(A1:A999)", None),
            "999"
        );
        let formula = "=SUM(A1:A999)+SUM(A1:A999)+SUM(A1:A999)+SUM(A1:A999)+SUM(A1:A999)";
        assert!(is_allowed_formula_instruction(formula));
        assert_eq!(
            evaluate_table_cell_formula(&grid, 999, 0, formula, None),
            "!Limit Exceeded"
        );
    }

    #[test]
    fn parse_cell_number_and_negative_multi_section_pictures() {
        assert_eq!(parse_cell_number("(100)"), Some(-100.0));
        assert_eq!(parse_cell_number("-$20.50"), Some(-20.5));
        assert_eq!(parse_cell_number("$-20.50"), Some(-20.5));
        assert_eq!(parse_cell_number("12.5%"), Some(0.125));
        assert_eq!(parse_cell_number("(12.5%)"), Some(-0.125));
        assert_eq!(parse_cell_number("1,234.56"), Some(1234.56));
        assert_eq!(parse_cell_number("+42"), Some(42.0));
        assert_eq!(parse_cell_number("\u{00a0}42\u{00a0}"), Some(42.0));

        for invalid in [
            "",
            "   ",
            "abc",
            "1,23",
            "12,34,56",
            ",123",
            "123,",
            "1.2.3",
            "1,234.5,6",
        ] {
            assert_eq!(parse_cell_number(invalid), None, "input `{invalid}`");
        }

        assert_eq!(
            format_formula_number(-1234.5, Some("$#,##0.00;($#,##0.00)")),
            "($1,234.50)"
        );
        assert_eq!(
            format_formula_number(1234.5, Some("$#,##0.00;($#,##0.00)")),
            "$1,234.50"
        );
        assert_eq!(
            format_formula_number(-0.001, Some("$#,##0.00;($#,##0.00)")),
            "$0.00"
        );
        assert_eq!(
            format_formula_number(0.0, Some("#,##0.00;(#,##0.00);0.0")),
            "0.0"
        );
        assert_eq!(format_formula_number(-42.0, Some("$#,##0.00")), "-$42.00");
        assert_eq!(format_formula_number(0.5, Some("#.00")), ".50");
        assert_eq!(format_formula_number(0.0000001, Some("General")), "0");
    }

    #[test]
    fn format_with_picture_supports_locale_decimal_and_grouping_separators() {
        assert_eq!(format_formula_number(1234.5, Some("#.##0,00")), "1.234,50");
        assert_eq!(
            format_formula_number(1234.5, Some("#.##0,00 €")),
            "1.234,50 €"
        );
        assert_eq!(
            format_formula_number(-1234.5, Some("# ##0,00 ₽")),
            "-1 234,50 ₽"
        );
        assert_eq!(
            format_formula_number(1234.5, Some("R$ #.##0,00")),
            "R$ 1.234,50"
        );
        assert_eq!(format_formula_number(0.25, Some("0,00%")), "25,00%");
        assert_eq!(format_formula_number(1234.5, Some("#.##0")), "1.235");
        assert_eq!(format_formula_number(1234.5, Some("# ##0")), "1 235");
        assert_eq!(format_formula_number(1234.5, Some("¥#,##0")), "¥1,235");
        assert_eq!(format_formula_number(0.5, Some("#,00")), ",50");
        assert_eq!(
            format_formula_number(-1234.5, Some("#.##0,00;(#.##0,00)")),
            "(1.234,50)"
        );
        assert_eq!(
            format_formula_number(1234.5, Some("#\u{00a0}##0,00")),
            "1\u{00a0}234,50"
        );
    }

    #[test]
    fn syntax_switches_and_grid_metadata_edge_cases() {
        assert!(is_allowed_formula_instruction(
            r#"=SUM(A1:B2) \* MERGEFORMAT \# "$#,##0.00""#
        ));
        assert_eq!(
            strip_formula_picture(r#"=SUM(A1:B2) \# "0.00" \* MERGEFORMAT"#),
            "=SUM(A1:B2)"
        );
        assert_eq!(
            extract_formula_picture(r#"=SUM(A1:B2) \# "$#,##0.00" \* ARABIC"#),
            Some("$#,##0.00".to_owned())
        );

        for bad in [
            "=SUM()",
            "=ROUND(1)",
            "=ABS(ABOVE)",
            "=ABOVE",
            "=ABOVE + 1",
            "=A1:2",
            "=A0",
            "=AAA1",
            r#"=1 \# """#,
            r#"=1 \# "unclosed"#,
            r"=1 \* BOGUS",
            "=1\n+2",
        ] {
            assert!(
                !is_allowed_formula_instruction(bad),
                "expected reject `{bad}`"
            );
        }

        let grid = grid_from_tbl_xml(
            r#"<w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
               <w:tr><w:tc><w:p><w:fldSimple w:instr="=1+2 \# &quot;0.00&quot;"><w:r><w:t>3.00</w:t></w:r></w:fldSimple></w:p></w:tc></w:tr>"#,
        );
        assert_eq!(
            grid.cell_formula(0, 0),
            Some((r#"=1+2 \# "0.00""#, Some("0.00")))
        );
        assert_eq!(grid.cell_formula(5, 5), None);
    }
}
