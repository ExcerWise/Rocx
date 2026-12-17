use super::*;

/// Input format selected inside [`EquationDialogState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EquationInputMode {
    #[default]
    Latex,
    Linear,
}

/// Structure template palette categories (`9` categories).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EquationStructureCategory {
    #[default]
    Fractions,
    Scripts,
    Radicals,
    Integrals,
    LargeOperators,
    Brackets,
    Functions,
    Accents,
    MatricesCases,
}

/// Single graphical structure template item emitting clean LaTeX.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EquationTemplateItem {
    pub id_suffix: &'static str,
    pub display_label: &'static str,
    pub latex: &'static str,
}

impl EquationStructureCategory {
    pub const ALL: [Self; 9] = [
        Self::Fractions,
        Self::Scripts,
        Self::Radicals,
        Self::Integrals,
        Self::LargeOperators,
        Self::Brackets,
        Self::Functions,
        Self::Accents,
        Self::MatricesCases,
    ];
}

/// Math symbol palette categories (`5` categories).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EquationSymbolCategory {
    #[default]
    BasicMath,
    Greek,
    OperatorsRelations,
    Arrows,
    SetsLogic,
}

/// Single graphical symbol palette entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EquationSymbolItem {
    pub glyph: &'static str,
    pub latex: &'static str,
}

impl EquationSymbolCategory {
    pub const ALL: [Self; 5] = [
        Self::BasicMath,
        Self::Greek,
        Self::OperatorsRelations,
        Self::Arrows,
        Self::SetsLogic,
    ];
}

/// Model state for [`crate::state::ActiveDialog::Equation`] (Graphical + Native LaTeX Equation Editor).
#[derive(Debug, Clone, Default)]
pub struct EquationDialogState {
    /// Target OMML equation `NodeId` when editing an existing equation; `None` for insertion.
    pub editing_equation_id: Option<u64>,
    /// Active editor input mode (`LaTeX` or `Linear`).
    pub mode: EquationInputMode,
    /// Placement mode: `true` for Display block (`<m:oMathPara>`), `false` for Inline (`<m:oMath>`).
    pub display: bool,
    /// Active editor buffer (`LaTeX` source or `Linear` text depending on `mode`).
    pub source_text: String,
    /// Selected category tab inside the 9-category Structure Palette.
    pub active_structure_cat: EquationStructureCategory,
    /// Selected category tab inside the 5-category Symbol Palette.
    pub active_symbol_cat: EquationSymbolCategory,
    /// Live rasterized `vello_cpu` preview image.
    pub preview_image: Option<std::sync::Arc<gpui_kit::RenderImage>>,
    /// Structured parse error emitted during live preview compilation.
    pub preview_error: Option<rocx_store::LatexError>,
    /// Validation message displayed inline on confirm failure.
    pub validation_error: Option<String>,
}

impl EquationDialogState {
    /// Populates the Equation Editor from `equation.inspect` when editing or invoking a contextual
    /// structure slot, or opens in clean insert mode for `insert.equation`.
    pub fn from_session(
        session: &mut EditorSession,
        target_equation_id: Option<u64>,
        template_slot_id: Option<&str>,
    ) -> Self {
        let mut st = Self::default();
        let is_context_slot =
            target_equation_id.is_some() || template_slot_id != Some("insert.equation");
        if is_context_slot && let Ok(cmd_id) = CommandId::new("equation.inspect") {
            let params = if let Some(id) = target_equation_id {
                json!({ "equationId": id })
            } else if let Some(near_id) = equation_id_near_caret(session) {
                json!({ "equationId": near_id.0 })
            } else {
                json!({})
            };
            if let Ok(out) = session.execute_command(CommandRequest::new(cmd_id, params)) {
                st.editing_equation_id = out.data["equationId"].as_u64();
                st.display = out.data["display"].as_bool().unwrap_or(false);
                st.source_text = out.data["latex"].as_str().unwrap_or("").to_owned();
                st.mode = EquationInputMode::Latex;
            }
        }
        if let Some(slot_id) = template_slot_id
            && let Some((cat, snip)) = equation_slot_template(slot_id)
        {
            st.active_structure_cat = cat;
            st.insert_structure_template(snip);
        }
        st
    }

    /// Inserts a LaTeX template from the Structure Palette into the editor buffer.
    pub fn insert_structure_template(&mut self, latex_snippet: &str) {
        self.mode = EquationInputMode::Latex;
        append_equation_snippet(&mut self.source_text, latex_snippet);
        self.validation_error = None;
    }

    /// Inserts a symbol from the Symbol Palette (`LaTeX` macro or Unicode glyph depending on `mode`).
    pub fn insert_symbol(&mut self, latex_snippet: &str, glyph: &str) {
        let text = match self.mode {
            EquationInputMode::Latex => latex_snippet,
            EquationInputMode::Linear => glyph,
        };
        append_equation_snippet(&mut self.source_text, text);
        self.validation_error = None;
    }

    /// Replaces `preview_image` while deferring previous GPU texture release into `drops`.
    pub fn replace_preview_image(
        &mut self,
        next: Option<std::sync::Arc<gpui_kit::RenderImage>>,
        drops: &mut Vec<std::sync::Arc<gpui_kit::RenderImage>>,
    ) {
        if let Some(prev) = self.preview_image.take() {
            drops.push(prev);
        }
        self.preview_image = next;
    }

    /// Compiles `source_text` into an OMML element for preview, updating `preview_error`.
    pub(super) fn compile_preview_omml(
        &mut self,
        alloc: &mut rocx_store::NodeIdAllocator,
    ) -> Result<std::sync::Arc<OoxmlElement>, String> {
        let trimmed = self.source_text.trim();
        if trimmed.is_empty() {
            self.preview_error = None;
            return Err("empty equation".to_owned());
        }
        match self.mode {
            EquationInputMode::Latex => {
                match rocx_store::latex_to_omml(trimmed, self.display, alloc) {
                    Ok(elem) => {
                        self.preview_error = None;
                        Ok(elem)
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        self.preview_error = Some(err);
                        Err(msg)
                    }
                }
            }
            EquationInputMode::Linear => {
                if !is_valid_linear_equation_text(trimmed) {
                    let err = rocx_store::LatexError {
                        offset: 0,
                        message: "invalid XML 1.0 character in equation".to_owned(),
                    };
                    let msg = err.to_string();
                    self.preview_error = Some(err);
                    return Err(msg);
                }
                self.preview_error = None;
                Ok(rocx_store::linear_text_to_omml(
                    trimmed,
                    self.display,
                    alloc,
                ))
            }
        }
    }

    /// Compiles `source_text` via `latex_to_omml` -> `rocx-layout::omml` -> `rocx-paint-ir`
    /// and rasterizes a live `vello_cpu` preview tile.
    pub fn render_preview_tile(
        &mut self,
        pkg: &OoxmlPackage,
        fonts: &rocx_fonts::FontRegistry,
        dark_canvas: bool,
        width_px: u32,
        height_px: u32,
    ) -> Result<rocx_render::RgbaTile, String> {
        let mut alloc = rocx_store::NodeIdAllocator::new();
        let omml_root = self.compile_preview_omml(&mut alloc)?;
        let w_px = width_px.max(16);
        let h_px = height_px.max(16);
        let measurer = rocx_fonts::BorrowedTextMeasurer::new(fonts);
        let mut base_style = rocx_layout::ResolvedRunStyle::default();
        base_style.font_size_pt = 16.0;
        let math = rocx_layout::omml::layout_omml_preview(
            &omml_root,
            pkg.main_part_id(),
            &base_style,
            &measurer,
        );
        let list = rocx_paint_ir::paint_math_box_preview(
            &math,
            f64::from(w_px),
            f64::from(h_px),
            dark_canvas,
        )
        .map_err(|e| e.to_string())?;
        let req = rocx_render::TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: w_px,
            height_px: h_px,
        };
        rocx_render::rasterize_page_tile(
            &list,
            &req,
            &rocx_render::FontRegistryGlyphProvider(fonts),
        )
        .map_err(|e| e.to_string())
    }

    /// Re-renders `preview_image` for live display inside the modal, queueing old GPU drops.
    pub fn refresh_preview_image(
        &mut self,
        pkg: &OoxmlPackage,
        fonts: &rocx_fonts::FontRegistry,
        dark_canvas: bool,
        width_px: u32,
        height_px: u32,
        drops: &mut Vec<std::sync::Arc<gpui_kit::RenderImage>>,
    ) {
        let next = self
            .render_preview_tile(pkg, fonts, dark_canvas, width_px, height_px)
            .ok()
            .and_then(|tile| crate::tile_cache::rgba_tile_into_render_image(tile).ok());
        self.replace_preview_image(next, drops);
    }

    /// Validates editor state and constructs `insert.equation` or `equation.update`.
    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let trimmed = self.source_text.trim();
        if trimmed.is_empty() {
            return Err(cat.translate("equationPopup.refused"));
        }
        let mut params = match self.mode {
            EquationInputMode::Latex => {
                let mut alloc = rocx_store::NodeIdAllocator::new();
                if let Err(err) = rocx_store::latex_to_omml(trimmed, self.display, &mut alloc) {
                    return Err(format_latex_error(&err, cat));
                }
                json!({
                    "latex": trimmed,
                    "display": self.display,
                })
            }
            EquationInputMode::Linear => {
                if !is_valid_linear_equation_text(trimmed) {
                    return Err(cat.translate("equationPopup.refused"));
                }
                json!({
                    "linearText": trimmed,
                    "display": self.display,
                })
            }
        };
        if let Some(eq_id) = self.editing_equation_id {
            if let Some(map) = params.as_object_mut() {
                map.insert("equationId".to_owned(), json!(eq_id));
            }
            Ok(cmd_req("equation.update", params))
        } else {
            Ok(cmd_req("insert.equation", params))
        }
    }
}
