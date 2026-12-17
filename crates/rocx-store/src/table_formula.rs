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

mod eval;

mod table_formula_grid;
use self::table_formula_grid::{
    bool_num, floats_equal, parse_cell_coord, parse_direction, parse_formula_ast, reduce_aggregate,
};
pub(crate) use self::table_formula_grid::{collect_cell_text, find_table_and_cell_coords};
pub use self::table_formula_grid::{
    collect_formula_fields_in_cell, evaluate_table_cell_formula, extract_formula_picture,
    extract_table_formula_grid, format_formula_number, is_allowed_formula_instruction,
    parse_cell_number, strip_formula_picture,
};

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

struct EvalContext<'a> {
    grid: &'a TableFormulaGrid,
    visiting: BTreeSet<(usize, usize)>,
    memo: BTreeMap<(usize, usize), Option<f64>>,
    steps: usize,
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

#[cfg(test)]
mod tests;
