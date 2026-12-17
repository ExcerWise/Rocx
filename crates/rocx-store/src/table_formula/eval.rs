use super::{
    BTreeMap, BTreeSet, BinaryOp, CellCoord, Direction, EvalContext, Expr, FormulaError,
    FormulaFunc, MAX_FORMULA_RANGE_CELLS, MAX_FORMULA_STEPS, NodeId, TableFormulaCell,
    TableFormulaGrid, UnaryOp, bool_num, floats_equal, parse_cell_number, parse_formula_ast,
    reduce_aggregate,
};

impl<'a> EvalContext<'a> {
    pub(super) fn new(grid: &'a TableFormulaGrid) -> Self {
        Self {
            grid,
            visiting: BTreeSet::new(),
            memo: BTreeMap::new(),
            steps: 0,
        }
    }

    pub(super) fn tick(&mut self) -> Result<(), FormulaError> {
        self.steps += 1;
        if self.steps > MAX_FORMULA_STEPS {
            Err(FormulaError::LimitExceeded)
        } else {
            Ok(())
        }
    }

    pub(super) fn eval_scalar(
        &mut self,
        expr: &Expr,
        origin: (usize, usize),
    ) -> Result<f64, FormulaError> {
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

    pub(super) fn eval_binary(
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

    pub(super) fn eval_func(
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

    pub(super) fn eval_round(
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

    pub(super) fn eval_mod(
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

    pub(super) fn eval_logic_all(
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

    pub(super) fn eval_logic_any(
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

    pub(super) fn eval_aggregate(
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

    pub(super) fn collect_directional(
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

    pub(super) fn visit_directional_slot(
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

    pub(super) fn collect_rect(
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

    pub(super) fn eval_cell_coord(
        &mut self,
        coord: CellCoord,
    ) -> Result<Option<f64>, FormulaError> {
        if coord.row_0 >= self.grid.num_rows || coord.col_0 >= self.grid.num_cols {
            return Err(FormulaError::OutOfRange);
        }
        let Some(cell) = self.grid.anchor_cell_at(coord.row_0, coord.col_0) else {
            return Ok(None);
        };
        self.eval_anchor_cell(cell)
    }

    pub(super) fn eval_anchor_cell(
        &mut self,
        cell: &TableFormulaCell,
    ) -> Result<Option<f64>, FormulaError> {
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
