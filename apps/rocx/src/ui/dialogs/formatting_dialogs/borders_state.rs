use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BordersShadingDialogState {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
    pub border_style: String,
    pub width_eighths_pt: u32,
    pub color_hex: String,
    pub shading_fill_hex: String,
    pub validation_error: Option<String>,
}

impl Default for BordersShadingDialogState {
    fn default() -> Self {
        Self {
            top: false,
            bottom: false,
            left: false,
            right: false,
            border_style: "single".to_owned(),
            width_eighths_pt: 6,
            color_hex: "000000".to_owned(),
            shading_fill_hex: "clear".to_owned(),
            validation_error: None,
        }
    }
}

impl BordersShadingDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let caret = resolve_caret_formatting(session);
        let p = &caret.paragraph_style;
        let mut out = Self::default();
        if let Some(bdr) = &p.borders {
            out.top = bdr.top.as_ref().is_some_and(|e| e.val.as_ref() != "none");
            out.bottom = bdr
                .bottom
                .as_ref()
                .is_some_and(|e| e.val.as_ref() != "none");
            out.left = bdr.left.as_ref().is_some_and(|e| e.val.as_ref() != "none");
            out.right = bdr.right.as_ref().is_some_and(|e| e.val.as_ref() != "none");
            if let Some(edge) = bdr
                .top
                .as_ref()
                .or(bdr.bottom.as_ref())
                .or(bdr.left.as_ref())
                .or(bdr.right.as_ref())
            {
                if edge.val.as_ref() != "none" {
                    out.border_style = edge.val.to_string();
                }
                if let Some(c) = edge.color {
                    out.color_hex = format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b);
                }
            }
        }
        if let Some(fill) = p.shading_color {
            out.shading_fill_hex = format!("{:02X}{:02X}{:02X}", fill.r, fill.g, fill.b);
        }
        out
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let color =
            normalize_hex_or_auto(&self.color_hex, true, cat)?.unwrap_or_else(|| "auto".to_owned());
        let shading = normalize_hex_or_auto(&self.shading_fill_hex, true, cat)?
            .unwrap_or_else(|| "clear".to_owned());
        let mut edges = Vec::with_capacity(4);
        for (name, on) in [
            ("top", self.top),
            ("left", self.left),
            ("bottom", self.bottom),
            ("right", self.right),
        ] {
            let val = if on {
                self.border_style.as_str()
            } else {
                "none"
            };
            edges.push(json!({
                "edge": name,
                "val": val,
                "sizeEighthsPt": self.width_eighths_pt,
                "spacePt": 4,
                "color": color,
            }));
        }
        Ok(vec![
            cmd_req("paragraph.borders", json!({ "edges": edges })),
            cmd_req("paragraph.shading", json!({ "fill": shading })),
        ])
    }
}
