use super::{
    BezPath, KurboArc, MAX_VML_PATH_COMMANDS, MAX_VML_POINTS, Point, Rect, ShapePathFillMode,
    ShapeSubpath, VmlFormulaEnv, VmlPathParser,
};

impl<'a> VmlPathParser<'a> {
    pub(super) fn new(
        path_str: &'a str,
        env: &'a VmlFormulaEnv,
        coord_origin: (f64, f64),
        coord_size: (f64, f64),
        rect: Rect,
    ) -> Self {
        Self {
            bytes: path_str.as_bytes(),
            pos: 0,
            env,
            ox: coord_origin.0,
            oy: coord_origin.1,
            sx: coord_size.0,
            sy: coord_size.1,
            w: rect.width(),
            h: rect.height(),
            subpaths: Vec::new(),
            cur_path: BezPath::new(),
            cur_fill_mode: ShapePathFillMode::Norm,
            cur_stroke: true,
            cur_pt: Point::ZERO,
            sub_start: Point::ZERO,
            has_cur: false,
            cmd_count: 0,
            pt_count: 0,
        }
    }

    pub(super) fn map_pt(&self, vx: f64, vy: f64) -> Point {
        Point::new(
            ((vx - self.ox) / self.sx) * self.w,
            ((vy - self.oy) / self.sy) * self.h,
        )
    }

    pub(super) fn map_delta(&self, dx: f64, dy: f64) -> (f64, f64) {
        ((dx / self.sx) * self.w, (dy / self.sy) * self.h)
    }

    pub(super) fn flush_subpath(&mut self) {
        if !self.cur_path.elements().is_empty() {
            let path = std::mem::take(&mut self.cur_path);
            self.subpaths.push(ShapeSubpath {
                path,
                fill_mode: self.cur_fill_mode,
                stroke: self.cur_stroke,
            });
        }
        self.cur_fill_mode = ShapePathFillMode::Norm;
        self.cur_stroke = true;
        self.has_cur = false;
    }

    pub(super) fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    pub(super) fn next_cmd(&mut self) -> Option<&'static str> {
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_alphabetic() {
                let two = if self.pos + 1 < self.bytes.len() {
                    let b2 = self.bytes[self.pos + 1];
                    if b2.is_ascii_alphabetic() {
                        match [b.to_ascii_lowercase(), b2.to_ascii_lowercase()] {
                            [b'a', b't'] => Some("at"),
                            [b'a', b'r'] => Some("ar"),
                            [b'a', b'e'] => Some("ae"),
                            [b'a', b'l'] => Some("al"),
                            [b'w', b'a'] => Some("wa"),
                            [b'w', b'r'] => Some("wr"),
                            [b'q', b'b'] => Some("qb"),
                            [b'n', b'f'] => Some("nf"),
                            [b'n', b's'] => Some("ns"),
                            _ => None,
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(cmd) = two {
                    self.pos += 2;
                    return Some(cmd);
                }
                self.pos += 1;
                return Some(match b.to_ascii_lowercase() {
                    b'm' => "m",
                    b'l' => "l",
                    b'c' => "c",
                    b'v' => "v",
                    b'r' => "r",
                    b't' => "t",
                    b'x' => "x",
                    b'e' => "e",
                    _ => continue,
                });
            }
            self.pos += 1;
        }
        None
    }

    pub(super) fn read_params(&mut self) -> Vec<f64> {
        let mut params = Vec::new();
        let mut expect_param = false;
        while self.pos < self.bytes.len() && params.len() < 1024 {
            self.skip_ws();
            if self.pos >= self.bytes.len() {
                break;
            }
            let b = self.bytes[self.pos];
            if b.is_ascii_alphabetic() {
                break;
            }
            if b == b',' {
                if expect_param || params.is_empty() {
                    params.push(0.0);
                }
                expect_param = true;
                self.pos += 1;
                continue;
            }
            if let Some(val) = self.read_single_value() {
                params.push(val);
                expect_param = false;
            } else {
                self.pos += 1;
            }
        }
        if expect_param {
            params.push(0.0);
        }
        params
    }

    pub(super) fn read_single_value(&mut self) -> Option<f64> {
        let start = self.pos;
        let b = *self.bytes.get(self.pos)?;
        if b == b'@' || b == b'#' {
            self.pos += 1;
            if self.bytes.get(self.pos) == Some(&b'#') {
                self.pos += 1;
            }
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            let tok = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
            return Some(self.env.resolve_tok(tok));
        }
        if b == b'+' || b == b'-' || b == b'.' || b.is_ascii_digit() {
            if b == b'+' || b == b'-' {
                self.pos += 1;
            }
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            if self.bytes.get(self.pos) == Some(&b'.') {
                self.pos += 1;
                while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                    self.pos += 1;
                }
            }
            let tok = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
            return <f64 as lexical_parse_float::FromLexical>::from_lexical(tok.as_bytes())
                .ok()
                .filter(|v| v.is_finite());
        }
        None
    }

    pub(super) fn push_move(&mut self, p: Point) {
        if self.pt_count >= MAX_VML_POINTS {
            return;
        }
        self.cur_path.move_to(p);
        self.cur_pt = p;
        self.sub_start = p;
        self.has_cur = true;
        self.pt_count += 1;
    }

    pub(super) fn push_line(&mut self, p: Point) {
        if self.pt_count >= MAX_VML_POINTS {
            return;
        }
        if !self.has_cur {
            self.push_move(p);
            return;
        }
        self.cur_path.line_to(p);
        self.cur_pt = p;
        self.pt_count += 1;
    }

    pub(super) fn push_curve(&mut self, p1: Point, p2: Point, p3: Point) {
        if self.pt_count + 3 > MAX_VML_POINTS {
            return;
        }
        if !self.has_cur {
            self.push_move(Point::ZERO);
        }
        self.cur_path.curve_to(p1, p2, p3);
        self.cur_pt = p3;
        self.pt_count += 3;
    }

    pub(super) fn push_quad(&mut self, c: Point, p: Point) {
        if self.pt_count + 2 > MAX_VML_POINTS {
            return;
        }
        if !self.has_cur {
            self.push_move(Point::ZERO);
        }
        self.cur_path.quad_to(c, p);
        self.cur_pt = p;
        self.pt_count += 2;
    }

    pub(super) fn run(mut self) -> Vec<ShapeSubpath> {
        while let Some(cmd) = self.next_cmd() {
            self.cmd_count += 1;
            if self.cmd_count > MAX_VML_PATH_COMMANDS || self.pt_count >= MAX_VML_POINTS {
                break;
            }
            let params = self.read_params();
            match cmd {
                "m" => self.exec_move(&params, false),
                "t" => self.exec_move(&params, true),
                "l" => self.exec_line(&params, false),
                "r" => self.exec_line(&params, true),
                "c" => self.exec_curve(&params, false),
                "v" => self.exec_curve(&params, true),
                "qb" => self.exec_quad(&params),
                "at" | "ar" | "wa" | "wr" => self.exec_box_arc(cmd, &params),
                "ae" | "al" => self.exec_angle_ellipse(cmd, &params),
                "nf" => self.cur_fill_mode = ShapePathFillMode::None,
                "ns" => self.cur_stroke = false,
                "x" => {
                    if self.has_cur {
                        self.cur_path.close_path();
                        self.cur_pt = self.sub_start;
                    }
                }
                "e" => self.flush_subpath(),
                _ => {}
            }
        }
        self.flush_subpath();
        self.subpaths
    }

    pub(super) fn exec_move(&mut self, params: &[f64], rel: bool) {
        if params.len() < 2 {
            return;
        }
        let p0 = if rel {
            let (dx, dy) = self.map_delta(params[0], params[1]);
            Point::new(self.cur_pt.x + dx, self.cur_pt.y + dy)
        } else {
            self.map_pt(params[0], params[1])
        };
        self.push_move(p0);
        self.exec_line(&params[2..], rel);
    }

    pub(super) fn exec_line(&mut self, params: &[f64], rel: bool) {
        for &[x, y] in params.as_chunks::<2>().0 {
            let p = if rel {
                let (dx, dy) = self.map_delta(x, y);
                Point::new(self.cur_pt.x + dx, self.cur_pt.y + dy)
            } else {
                self.map_pt(x, y)
            };
            self.push_line(p);
        }
    }

    pub(super) fn exec_curve(&mut self, params: &[f64], rel: bool) {
        for &[x1, y1, x2, y2, x3, y3] in params.as_chunks::<6>().0 {
            let (p1, p2, p3) = if rel {
                let (dx1, dy1) = self.map_delta(x1, y1);
                let (dx2, dy2) = self.map_delta(x2, y2);
                let (dx3, dy3) = self.map_delta(x3, y3);
                (
                    Point::new(self.cur_pt.x + dx1, self.cur_pt.y + dy1),
                    Point::new(self.cur_pt.x + dx2, self.cur_pt.y + dy2),
                    Point::new(self.cur_pt.x + dx3, self.cur_pt.y + dy3),
                )
            } else {
                (
                    self.map_pt(x1, y1),
                    self.map_pt(x2, y2),
                    self.map_pt(x3, y3),
                )
            };
            self.push_curve(p1, p2, p3);
        }
    }

    pub(super) fn exec_quad(&mut self, params: &[f64]) {
        let pts: Vec<Point> = params
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[x, y]| self.map_pt(x, y))
            .collect();
        if pts.len() < 2 {
            if let Some(&p) = pts.first() {
                self.push_line(p);
            }
            return;
        }
        if pts.len() == 2 {
            self.push_quad(pts[0], pts[1]);
            return;
        }
        for i in 0..pts.len() - 2 {
            let mid = Point::new(
                (pts[i].x + pts[i + 1].x) * 0.5,
                (pts[i].y + pts[i + 1].y) * 0.5,
            );
            self.push_quad(pts[i], mid);
        }
        self.push_quad(pts[pts.len() - 2], pts[pts.len() - 1]);
    }

    pub(super) fn exec_box_arc(&mut self, cmd: &str, params: &[f64]) {
        let clockwise = matches!(cmd, "wa" | "wr");
        let line_to_start = matches!(cmd, "at" | "wa");
        for &[l, t, r, b, sx, sy, ex, ey] in params.as_chunks::<8>().0 {
            let tl = self.map_pt(l, t);
            let br = self.map_pt(r, b);
            let sp = self.map_pt(sx, sy);
            let ep = self.map_pt(ex, ey);
            let cx = (tl.x + br.x) * 0.5;
            let cy = (tl.y + br.y) * 0.5;
            let rx = (br.x - tl.x).abs() * 0.5;
            let ry = (br.y - tl.y).abs() * 0.5;
            if rx < 1e-6 || ry < 1e-6 {
                continue;
            }
            let a0 = ((sp.y - cy) / ry).atan2((sp.x - cx) / rx);
            let a1 = ((ep.y - cy) / ry).atan2((ep.x - cx) / rx);
            let two_pi = std::f64::consts::TAU;
            let mut sweep = a1 - a0;
            if clockwise {
                while sweep <= 0.0 {
                    sweep += two_pi;
                }
            } else {
                while sweep >= 0.0 {
                    sweep -= two_pi;
                }
            }
            let start_on_arc = Point::new(cx + rx * a0.cos(), cy + ry * a0.sin());
            if line_to_start && self.has_cur {
                self.push_line(start_on_arc);
            } else {
                self.push_move(start_on_arc);
            }
            self.append_kurbo_arc(Point::new(cx, cy), (rx, ry), a0, sweep);
        }
    }

    pub(super) fn exec_angle_ellipse(&mut self, cmd: &str, params: &[f64]) {
        let line_to_start = cmd == "al";
        for &[cx_v, cy_v, rx_v, ry_v, a0_fd, sw_fd] in params.as_chunks::<6>().0 {
            let center = self.map_pt(cx_v, cy_v);
            let (rx, ry) = self.map_delta(rx_v, ry_v);
            let (rx, ry) = (rx.abs(), ry.abs());
            if rx < 1e-6 || ry < 1e-6 {
                continue;
            }
            let start_rad = -(a0_fd / 65_536.0).to_radians();
            let sweep_rad = -(sw_fd / 65_536.0).clamp(-360.0, 360.0).to_radians();
            let start_on_arc = Point::new(
                center.x + rx * start_rad.cos(),
                center.y + ry * start_rad.sin(),
            );
            if line_to_start && self.has_cur {
                self.push_line(start_on_arc);
            } else {
                self.push_move(start_on_arc);
            }
            self.append_kurbo_arc(center, (rx, ry), start_rad, sweep_rad);
        }
    }

    pub(super) fn append_kurbo_arc(
        &mut self,
        center: Point,
        radii: (f64, f64),
        start_rad: f64,
        sweep_rad: f64,
    ) {
        if sweep_rad.abs() < 1e-6 {
            return;
        }
        let arc = KurboArc::new(center, radii, start_rad, sweep_rad, 0.0);
        let mut beziers = Vec::new();
        arc.to_cubic_beziers(0.1, |p1, p2, p3| {
            beziers.push((p1, p2, p3));
        });
        for (p1, p2, p3) in beziers {
            self.push_curve(p1, p2, p3);
        }
    }
}
