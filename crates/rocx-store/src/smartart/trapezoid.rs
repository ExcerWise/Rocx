use super::{
    Arc, DspCanvas, DspCardStyle, EmuRect, NodeIdAllocator, OoxmlElement, OoxmlNode, OoxmlText,
    SmartArtColorPalette, a_elem, build_dsp_color_node, dsp_elem, palette_fill_spec, unprefixed,
    wrap_emu_label_lines,
};

impl DspCanvas {
    pub(super) fn new(palette: SmartArtColorPalette) -> Self {
        Self {
            alloc: NodeIdAllocator::new(),
            shapes: Vec::new(),
            palette,
            seq: 1,
        }
    }

    pub(super) fn connector_hex(&self) -> &'static str {
        match self.palette {
            SmartArtColorPalette::HighContrast => "111827",
            SmartArtColorPalette::Monochrome => "374151",
            _ => "4B5563",
        }
    }

    pub(super) fn stroke_hex(&self, slot_hex: &'static str) -> &'static str {
        match self.palette {
            SmartArtColorPalette::HighContrast => "FACC15",
            SmartArtColorPalette::Monochrome => "1F2937",
            _ => slot_hex,
        }
    }

    pub(super) fn stroke_width_emu(&self) -> &'static str {
        match self.palette {
            SmartArtColorPalette::HighContrast => "22225",
            _ => "12700",
        }
    }

    pub(super) fn build_tx_body(
        &mut self,
        rect: EmuRect,
        label: &str,
        text_hex: &str,
    ) -> Arc<OoxmlElement> {
        let (lines, sz) = wrap_emu_label_lines(label, rect.w, rect.h);
        let mut children = vec![
            OoxmlNode::Element(a_elem(
                &mut self.alloc,
                "bodyPr",
                vec![
                    unprefixed("wrap", "square"),
                    unprefixed("anchor", "ctr"),
                    unprefixed("lIns", "38100"),
                    unprefixed("rIns", "38100"),
                    unprefixed("tIns", "19050"),
                    unprefixed("bIns", "19050"),
                ],
                Vec::new(),
            )),
            OoxmlNode::Element(a_elem(&mut self.alloc, "lstStyle", Vec::new(), Vec::new())),
        ];
        if lines.is_empty() {
            let p = a_elem(&mut self.alloc, "p", Vec::new(), Vec::new());
            children.push(OoxmlNode::Element(p));
        } else {
            for line in lines {
                let p_pr = a_elem(
                    &mut self.alloc,
                    "pPr",
                    vec![unprefixed("algn", "ctr")],
                    Vec::new(),
                );
                let clr = a_elem(
                    &mut self.alloc,
                    "srgbClr",
                    vec![unprefixed("val", text_hex)],
                    Vec::new(),
                );
                let fill = a_elem(
                    &mut self.alloc,
                    "solidFill",
                    Vec::new(),
                    vec![OoxmlNode::Element(clr)],
                );
                let latin = a_elem(
                    &mut self.alloc,
                    "latin",
                    vec![unprefixed("typeface", "Calibri")],
                    Vec::new(),
                );
                let r_pr = a_elem(
                    &mut self.alloc,
                    "rPr",
                    vec![
                        unprefixed("lang", "en-US"),
                        unprefixed("sz", sz.to_string()),
                        unprefixed("b", "1"),
                    ],
                    vec![OoxmlNode::Element(fill), OoxmlNode::Element(latin)],
                );
                let t_leaf = Arc::new(OoxmlText {
                    id: self.alloc.alloc(),
                    value: line.into(),
                });
                let t_el = a_elem(
                    &mut self.alloc,
                    "t",
                    Vec::new(),
                    vec![OoxmlNode::Text(t_leaf)],
                );
                let r_el = a_elem(
                    &mut self.alloc,
                    "r",
                    Vec::new(),
                    vec![OoxmlNode::Element(r_pr), OoxmlNode::Element(t_el)],
                );
                let p_el = a_elem(
                    &mut self.alloc,
                    "p",
                    Vec::new(),
                    vec![OoxmlNode::Element(p_pr), OoxmlNode::Element(r_el)],
                );
                children.push(OoxmlNode::Element(p_el));
            }
        }
        dsp_elem(&mut self.alloc, "txBody", Vec::new(), Vec::new(), children)
    }

    pub(super) fn build_xfrm(&mut self, rect: EmuRect, flip_h: bool, flip_v: bool) -> OoxmlNode {
        let off = a_elem(
            &mut self.alloc,
            "off",
            vec![
                unprefixed("x", rect.x.to_string()),
                unprefixed("y", rect.y.to_string()),
            ],
            Vec::new(),
        );
        let ext = a_elem(
            &mut self.alloc,
            "ext",
            vec![
                unprefixed("cx", rect.w.max(1).to_string()),
                unprefixed("cy", rect.h.max(1).to_string()),
            ],
            Vec::new(),
        );
        let mut attrs = Vec::new();
        if flip_h {
            attrs.push(unprefixed("flipH", "1"));
        }
        if flip_v {
            attrs.push(unprefixed("flipV", "1"));
        }
        OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "xfrm",
            attrs,
            vec![OoxmlNode::Element(off), OoxmlNode::Element(ext)],
        ))
    }

    pub(super) fn next_nv_sp_pr(&mut self, model_id: &str) -> OoxmlNode {
        self.seq += 1;
        let c_nv_pr = dsp_elem(
            &mut self.alloc,
            "cNvPr",
            vec![
                unprefixed("id", self.seq.to_string()),
                unprefixed("name", format!("Shape {}", self.seq)),
            ],
            Vec::new(),
            Vec::new(),
        );
        let c_nv_sp_pr = dsp_elem(
            &mut self.alloc,
            "cNvSpPr",
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );
        let _ = model_id;
        OoxmlNode::Element(dsp_elem(
            &mut self.alloc,
            "nvSpPr",
            Vec::new(),
            Vec::new(),
            vec![OoxmlNode::Element(c_nv_pr), OoxmlNode::Element(c_nv_sp_pr)],
        ))
    }

    pub(super) fn push_card(
        &mut self,
        model_id: &str,
        rect: EmuRect,
        prst: &str,
        color_idx: usize,
        label: &str,
    ) {
        self.push_card_styled(
            model_id,
            rect,
            prst,
            DspCardStyle {
                color_idx,
                alpha_100k: None,
                dashed_stroke: false,
            },
            label,
        );
    }

    pub(super) fn push_card_styled(
        &mut self,
        model_id: &str,
        rect: EmuRect,
        prst: &str,
        style: DspCardStyle<'_>,
        label: &str,
    ) {
        let fill_spec = palette_fill_spec(self.palette, style.color_idx);
        let xfrm = self.build_xfrm(rect, false, false);
        let av_lst = if prst == "roundRect" {
            let gd = a_elem(
                &mut self.alloc,
                "gd",
                vec![unprefixed("name", "adj"), unprefixed("fmla", "val 10000")],
                Vec::new(),
            );
            a_elem(
                &mut self.alloc,
                "avLst",
                Vec::new(),
                vec![OoxmlNode::Element(gd)],
            )
        } else {
            a_elem(&mut self.alloc, "avLst", Vec::new(), Vec::new())
        };
        let geom = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "prstGeom",
            vec![unprefixed("prst", prst)],
            vec![OoxmlNode::Element(av_lst)],
        ));
        let fill_clr = build_dsp_color_node(&mut self.alloc, fill_spec, style.alpha_100k);
        let solid_fill = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "solidFill",
            Vec::new(),
            vec![fill_clr],
        ));
        let stroke_hex = self.stroke_hex(fill_spec.srgb);
        let stroke_w = self.stroke_width_emu();
        let stroke_clr = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "srgbClr",
            vec![unprefixed("val", stroke_hex)],
            Vec::new(),
        ));
        let stroke_fill = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "solidFill",
            Vec::new(),
            vec![stroke_clr],
        ));
        let mut ln_children = vec![stroke_fill];
        if style.dashed_stroke {
            ln_children.push(OoxmlNode::Element(a_elem(
                &mut self.alloc,
                "prstDash",
                vec![unprefixed("val", "dash")],
                Vec::new(),
            )));
        }
        let ln = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "ln",
            vec![unprefixed("w", stroke_w)],
            ln_children,
        ));
        let sp_pr = OoxmlNode::Element(dsp_elem(
            &mut self.alloc,
            "spPr",
            Vec::new(),
            Vec::new(),
            vec![xfrm, geom, solid_fill, ln],
        ));
        let nv_sp_pr = self.next_nv_sp_pr(model_id);
        let text_hex = if style.alpha_100k.is_some() || fill_spec.dark_text {
            "111827"
        } else {
            "FFFFFF"
        };
        let tx_body = OoxmlNode::Element(self.build_tx_body(rect, label, text_hex));
        let sp = dsp_elem(
            &mut self.alloc,
            "sp",
            vec![unprefixed("modelId", model_id)],
            Vec::new(),
            vec![nv_sp_pr, sp_pr, tx_body],
        );
        self.shapes.push(OoxmlNode::Element(sp));
    }

    pub(super) fn push_trapezoid(
        &mut self,
        model_id: &str,
        rect: EmuRect,
        top_frac: f64,
        bot_frac: f64,
        color_idx: usize,
        label: &str,
    ) {
        let fill_spec = palette_fill_spec(self.palette, color_idx);
        let xfrm = self.build_xfrm(rect, false, false);
        let top_l = ((0.5 - 0.5 * top_frac) * 10000.0).round() as i64;
        let top_r = ((0.5 + 0.5 * top_frac) * 10000.0).round() as i64;
        let bot_l = ((0.5 - 0.5 * bot_frac) * 10000.0).round() as i64;
        let bot_r = ((0.5 + 0.5 * bot_frac) * 10000.0).round() as i64;

        let mut path_children = Vec::new();
        let pt_node = |alloc: &mut NodeIdAllocator, tag: &str, x: i64, y: i64| {
            let pt = a_elem(
                alloc,
                "pt",
                vec![
                    unprefixed("x", x.to_string()),
                    unprefixed("y", y.to_string()),
                ],
                Vec::new(),
            );
            OoxmlNode::Element(a_elem(alloc, tag, Vec::new(), vec![OoxmlNode::Element(pt)]))
        };
        path_children.push(pt_node(&mut self.alloc, "moveTo", top_l, 0));
        if top_r > top_l {
            path_children.push(pt_node(&mut self.alloc, "lnTo", top_r, 0));
        }
        path_children.push(pt_node(&mut self.alloc, "lnTo", bot_r, 10000));
        path_children.push(pt_node(&mut self.alloc, "lnTo", bot_l, 10000));
        path_children.push(OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "close",
            Vec::new(),
            Vec::new(),
        )));

        let path_el = a_elem(
            &mut self.alloc,
            "path",
            vec![unprefixed("w", "10000"), unprefixed("h", "10000")],
            path_children,
        );
        let path_lst = a_elem(
            &mut self.alloc,
            "pathLst",
            Vec::new(),
            vec![OoxmlNode::Element(path_el)],
        );
        let cust_geom = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "custGeom",
            Vec::new(),
            vec![OoxmlNode::Element(path_lst)],
        ));
        let fill_clr = build_dsp_color_node(&mut self.alloc, fill_spec, None);
        let solid_fill = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "solidFill",
            Vec::new(),
            vec![fill_clr],
        ));
        let stroke_hex = self.stroke_hex(fill_spec.srgb);
        let stroke_w = self.stroke_width_emu();
        let stroke_clr = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "srgbClr",
            vec![unprefixed("val", stroke_hex)],
            Vec::new(),
        ));
        let stroke_fill = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "solidFill",
            Vec::new(),
            vec![stroke_clr],
        ));
        let ln = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "ln",
            vec![unprefixed("w", stroke_w)],
            vec![stroke_fill],
        ));
        let sp_pr = OoxmlNode::Element(dsp_elem(
            &mut self.alloc,
            "spPr",
            Vec::new(),
            Vec::new(),
            vec![xfrm, cust_geom, solid_fill, ln],
        ));
        let nv_sp_pr = self.next_nv_sp_pr(model_id);
        let text_hex = if fill_spec.dark_text {
            "111827"
        } else {
            "FFFFFF"
        };
        let tx_body = OoxmlNode::Element(self.build_tx_body(rect, label, text_hex));
        let sp = dsp_elem(
            &mut self.alloc,
            "sp",
            vec![unprefixed("modelId", model_id)],
            Vec::new(),
            vec![nv_sp_pr, sp_pr, tx_body],
        );
        self.shapes.push(OoxmlNode::Element(sp));
    }

    pub(super) fn push_line(
        &mut self,
        p0: (f64, f64),
        p1: (f64, f64),
        arrow: bool,
        width_emu: &str,
    ) {
        let (x0, y0) = p0;
        let (x1, y1) = p1;
        if (x1 - x0).hypot(y1 - y0) <= 12_700.0 {
            return;
        }
        let rect = EmuRect::from_bounds(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1));
        let xfrm = self.build_xfrm(rect, x1 < x0, y1 < y0);
        let av_lst = OoxmlNode::Element(a_elem(&mut self.alloc, "avLst", Vec::new(), Vec::new()));
        let geom = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "prstGeom",
            vec![unprefixed("prst", "line")],
            vec![av_lst],
        ));
        let no_fill = OoxmlNode::Element(a_elem(&mut self.alloc, "noFill", Vec::new(), Vec::new()));
        let conn_hex = self.connector_hex();
        let clr = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "srgbClr",
            vec![unprefixed("val", conn_hex)],
            Vec::new(),
        ));
        let sfill = OoxmlNode::Element(a_elem(&mut self.alloc, "solidFill", Vec::new(), vec![clr]));
        let mut ln_children = vec![sfill];
        if arrow {
            ln_children.push(OoxmlNode::Element(a_elem(
                &mut self.alloc,
                "tailEnd",
                vec![
                    unprefixed("type", "triangle"),
                    unprefixed("w", "med"),
                    unprefixed("len", "med"),
                ],
                Vec::new(),
            )));
        }
        let ln = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "ln",
            vec![unprefixed("w", width_emu)],
            ln_children,
        ));
        let sp_pr = OoxmlNode::Element(dsp_elem(
            &mut self.alloc,
            "spPr",
            Vec::new(),
            Vec::new(),
            vec![xfrm, geom, no_fill, ln],
        ));
        let nv_sp_pr = self.next_nv_sp_pr("");
        let sp = dsp_elem(
            &mut self.alloc,
            "sp",
            Vec::new(),
            Vec::new(),
            vec![nv_sp_pr, sp_pr],
        );
        self.shapes.push(OoxmlNode::Element(sp));
    }
}
