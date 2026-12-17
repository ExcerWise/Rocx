use super::*;

/// Model state for [`crate::state::ActiveDialog::SmartArt`].
#[derive(Clone, Debug)]
pub struct SmartArtDialogState {
    /// Selected drawing ID when editing an existing SmartArt diagram; `None` for insertion.
    pub editing_drawing_id: Option<u64>,
    /// Selected OOXML diagram layout family.
    pub layout: rocx_contracts::SmartArtLayoutKind,
    /// Selected theme-resolved palette variant.
    pub palette: rocx_contracts::SmartArtColorPalette,
    /// Diagram extent width in EMUs.
    pub width_emu: i64,
    /// Diagram extent height in EMUs.
    pub height_emu: i64,
    /// Hierarchical SmartArt nodes.
    pub nodes: Vec<rocx_store::SmartArtNode>,
    /// Currently selected node ID inside the tree editor.
    pub selected_node_id: Option<String>,
    /// Editable label text synced with `smartart.node_label` input.
    pub selected_label_text: String,
    /// Monotonic node sequence counter for generating unique node IDs.
    pub next_node_seq: usize,
    /// Rasterized live preview image rendered via `vello_cpu`.
    pub preview_image: Option<std::sync::Arc<gpui_kit::RenderImage>>,
    /// Validation message displayed inline inside the dialog.
    pub validation_error: Option<String>,
}

impl Default for SmartArtDialogState {
    fn default() -> Self {
        let spec = rocx_store::SmartArtSpec::default();
        let selected_node_id = spec.nodes.first().map(|n| n.id.clone());
        let selected_label_text = spec
            .nodes
            .first()
            .map_or_else(String::new, |n| n.label.clone());
        let next_node_seq = smartart_max_seq(&spec.nodes).saturating_add(1).max(4);
        Self {
            editing_drawing_id: None,
            layout: spec.layout,
            palette: spec.palette,
            width_emu: spec.width_emu,
            height_emu: spec.height_emu,
            nodes: spec.nodes,
            selected_node_id,
            selected_label_text,
            next_node_seq,
            preview_image: None,
            validation_error: None,
        }
    }
}

impl SmartArtDialogState {
    /// Populates the SmartArt modal state from an existing selected SmartArt drawing if present,
    /// or defaults to insertion mode with a 3-node template.
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let Some(drawing_id) = session.selection().selected_drawing() else {
            return Self::default();
        };
        let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
            return Self::default();
        };
        let Some(spec) =
            rocx_store::read_smartart_spec(session.package(), &part.part_id, drawing_id)
        else {
            return Self::default();
        };
        let selected_node_id = spec.nodes.first().map(|n| n.id.clone());
        let selected_label_text = spec
            .nodes
            .first()
            .map_or_else(String::new, |n| n.label.clone());
        let next_node_seq = smartart_max_seq(&spec.nodes).saturating_add(1).max(1);
        Self {
            editing_drawing_id: Some(drawing_id.0),
            layout: spec.layout,
            palette: spec.palette,
            width_emu: spec.width_emu,
            height_emu: spec.height_emu,
            nodes: spec.nodes,
            selected_node_id,
            selected_label_text,
            next_node_seq,
            preview_image: None,
            validation_error: None,
        }
    }

    /// Replaces `preview_image` while deferring old GPU texture teardown into `drops`.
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

    pub(super) fn alloc_new_node(&mut self) -> rocx_store::SmartArtNode {
        while smartart_node_exists(&self.nodes, &format!("n{}", self.next_node_seq)) {
            self.next_node_seq += 1;
        }
        let seq = self.next_node_seq;
        self.next_node_seq += 1;
        rocx_store::SmartArtNode {
            id: format!("n{seq}"),
            label: format!("Item {seq}"),
            role: rocx_store::SmartArtNodeRole::Subordinate,
            children: Vec::new(),
        }
    }

    /// Selects `id` if it exists in the diagram hierarchy and syncs `selected_label_text`.
    pub fn select_node(&mut self, id: &str) {
        if let Some(label) = smartart_find_label(&self.nodes, id) {
            let owned = label.to_owned();
            self.selected_node_id = Some(id.to_owned());
            self.selected_label_text = owned;
        }
    }

    /// Updates the currently selected node label from input text. Returns `true` if changed.
    pub fn set_selected_label(&mut self, value: &str) -> bool {
        self.selected_label_text = value.to_owned();
        let Some(target) = self.selected_node_id.clone() else {
            return false;
        };
        smartart_update_label(&mut self.nodes, &target, value)
    }

    /// Inserts a sibling node immediately after the selected node.
    pub fn add_sibling(&mut self) -> bool {
        if smartart_total_nodes(&self.nodes) >= rocx_store::MAX_SMARTART_NODES {
            return false;
        }
        let new_node = self.alloc_new_node();
        let inserted = match self.selected_node_id.clone() {
            Some(target) => smartart_add_sibling_in(&mut self.nodes, &target, &new_node),
            None => false,
        };
        if !inserted {
            self.nodes.push(new_node.clone());
        }
        self.selected_node_id = Some(new_node.id);
        self.selected_label_text = new_node.label;
        true
    }

    /// Appends a child node under the selected node if depth and node budgets permit.
    pub fn add_child(&mut self) -> bool {
        if smartart_total_nodes(&self.nodes) >= rocx_store::MAX_SMARTART_NODES {
            return false;
        }
        let Some(target) = self.selected_node_id.clone() else {
            return false;
        };
        let new_node = self.alloc_new_node();
        if !smartart_add_child_in(&mut self.nodes, 1, &target, &new_node) {
            return false;
        }
        self.selected_node_id = Some(new_node.id);
        self.selected_label_text = new_node.label;
        true
    }

    /// Promotes the selected node one hierarchy level closer to root.
    pub fn promote(&mut self) -> bool {
        let Some(target) = self.selected_node_id.as_deref() else {
            return false;
        };
        smartart_promote_in(&mut self.nodes, target)
    }

    /// Demotes the selected node into its preceding sibling's children list.
    pub fn demote(&mut self) -> bool {
        let Some(target) = self.selected_node_id.as_deref() else {
            return false;
        };
        smartart_demote_in(&mut self.nodes, 1, target)
    }

    /// Moves the selected node earlier among its siblings.
    pub fn move_up(&mut self) -> bool {
        let Some(target) = self.selected_node_id.as_deref() else {
            return false;
        };
        smartart_move_in(&mut self.nodes, target, -1)
    }

    /// Moves the selected node later among its siblings.
    pub fn move_down(&mut self) -> bool {
        let Some(target) = self.selected_node_id.as_deref() else {
            return false;
        };
        smartart_move_in(&mut self.nodes, target, 1)
    }

    /// Deletes the selected node and subtree while keeping at least one root node.
    pub fn delete_selected(&mut self) -> bool {
        let Some(target) = self.selected_node_id.clone() else {
            return false;
        };
        let SmartArtDeleteRes::Deleted(next) = smartart_delete_in(&mut self.nodes, true, &target)
        else {
            return false;
        };
        let resolved = next.or_else(|| self.nodes.first().map(|n| n.id.clone()));
        self.selected_label_text = resolved
            .as_deref()
            .and_then(|id| smartart_find_label(&self.nodes, id))
            .map_or_else(String::new, str::to_owned);
        self.selected_node_id = resolved;
        true
    }

    #[must_use]
    pub(super) fn to_spec(&self) -> rocx_store::SmartArtSpec {
        rocx_store::SmartArtSpec {
            layout: self.layout,
            palette: self.palette,
            width_emu: self.width_emu,
            height_emu: self.height_emu,
            nodes: self.nodes.clone(),
        }
    }

    /// Synthesizes vector shapes and rasterizes a live `vello_cpu` preview tile.
    pub fn render_preview_tile(
        &self,
        pkg: &rocx_store::OoxmlPackage,
        fonts: &rocx_fonts::FontRegistry,
        dark_canvas: bool,
        width_px: u32,
        height_px: u32,
    ) -> Result<rocx_render::RgbaTile, String> {
        let w_px = width_px.max(16);
        let h_px = height_px.max(16);
        let w_pt = f64::from(w_px);
        let h_pt = f64::from(h_px);
        let theme = rocx_layout::ThemeCatalog::from_package(pkg);
        let measurer = rocx_fonts::BorrowedTextMeasurer::new(fonts);
        let spec = self.to_spec();
        let bounds = kurbo::Rect::new(8.0, 8.0, (w_pt - 8.0).max(16.0), (h_pt - 8.0).max(16.0));
        let drawing_id = rocx_contracts::NodeId(self.editing_drawing_id.unwrap_or(1));
        let shapes = rocx_layout::smartart::synthesize_smartart_shapes(
            &spec,
            bounds,
            &theme,
            Some(&measurer),
            pkg.main_part_id(),
            drawing_id,
        );
        let list = rocx_paint_ir::paint_diagram_shapes_preview(&shapes, w_pt, h_pt, dark_canvas)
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

    /// Re-renders `preview_image` for live display inside the modal, queueing old textures for drop.
    pub fn refresh_preview_image(
        &mut self,
        pkg: &rocx_store::OoxmlPackage,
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

    /// Validates the diagram state and builds `insert.smartArt` or `smartArt.update`.
    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let total = smartart_total_nodes(&self.nodes);
        if total == 0
            || total > rocx_store::MAX_SMARTART_NODES
            || !smartart_nodes_valid(&self.nodes)
        {
            return Err(cat.translate("dialogs.validation.invalidNumber"));
        }
        let nodes_json = Value::Array(smartart_nodes_to_json(&self.nodes));
        if let Some(did) = self.editing_drawing_id {
            return Ok(cmd_req(
                "smartArt.update",
                json!({
                    "drawingId": did,
                    "layout": self.layout.as_id_str(),
                    "palette": self.palette.as_id_str(),
                    "widthEmu": self.width_emu,
                    "heightEmu": self.height_emu,
                    "nodes": nodes_json,
                }),
            ));
        }
        Ok(cmd_req(
            "insert.smartArt",
            json!({
                "layout": self.layout.as_id_str(),
                "palette": self.palette.as_id_str(),
                "widthEmu": self.width_emu,
                "heightEmu": self.height_emu,
                "nodes": nodes_json,
            }),
        ))
    }
}

/// Persistent modal state for inserting or editing an offline vector Barcode / QR Code.
#[derive(Clone, Debug)]
pub struct BarcodeDialogState {
    /// Selected drawing ID when editing an existing barcode; `None` for insertion.
    pub editing_drawing_id: Option<u64>,
    /// Active barcode symbology tab.
    pub symbology: BarcodeSymbology,
    /// Payload text bound to `barcode.payload`.
    pub payload: String,
    /// QR error correction level (`L`, `M`, `Q`, `H`).
    pub ec_level: QrErrorCorrection,
    /// Foreground hex RGB text bound to `barcode.fg_hex`.
    pub fg_hex_text: String,
    /// Background hex RGB text bound to `barcode.bg_hex`.
    pub bg_hex_text: String,
    /// When `true`, omits the background `<rect>` (`bg_hex: None`).
    pub transparent_bg: bool,
    /// Whether to draw human-readable text below the code.
    pub show_human_text: bool,
    /// Width measurement text bound to `barcode.width`.
    pub width_pt_text: String,
    /// Height measurement text bound to `barcode.height`.
    pub height_pt_text: String,
    /// Active measurement unit system for parsing/formatting dimensions.
    pub measurement_system: MeasurementSystem,
    /// Rasterized live preview image rendered offline via `vello_cpu`.
    pub preview_image: Option<std::sync::Arc<gpui_kit::RenderImage>>,
    /// Live preview error message shown when the current draft payload/color is invalid.
    pub preview_error: Option<String>,
    /// Validation message displayed inline inside the dialog banner.
    pub validation_error: Option<String>,
}

impl Default for BarcodeDialogState {
    fn default() -> Self {
        Self::from_spec_and_system(None, BarcodeSpec::default(), MeasurementSystem::Metric)
    }
}

impl BarcodeDialogState {
    pub(super) fn from_spec_and_system(
        editing_drawing_id: Option<u64>,
        spec: BarcodeSpec,
        measurement_system: MeasurementSystem,
    ) -> Self {
        let unit = measurement_system.default_length_unit();
        let w_pt = spec.width_emu as f64 / EMU_PER_PT;
        let h_pt = spec.height_emu as f64 / EMU_PER_PT;
        let (transparent_bg, bg_hex_text) = match spec.bg_hex {
            Some(bg) => (false, bg),
            None => (true, "FFFFFF".to_owned()),
        };
        Self {
            editing_drawing_id,
            symbology: spec.symbology,
            payload: spec.payload,
            ec_level: spec.ec_level,
            fg_hex_text: spec.fg_hex,
            bg_hex_text,
            transparent_bg,
            show_human_text: spec.show_human_text,
            width_pt_text: format_length(w_pt, unit),
            height_pt_text: format_length(h_pt, unit),
            measurement_system,
            preview_image: None,
            preview_error: None,
            validation_error: None,
        }
    }

    /// Populates barcode modal state from an existing selected barcode drawing if present.
    #[must_use]
    pub fn from_session_with_system(
        session: &EditorSession,
        measurement_system: MeasurementSystem,
    ) -> Self {
        if let Some(drawing_id) = session.selection().selected_drawing()
            && let Some(part) = story_part_ref(session.package(), session.selection().story())
            && let Some(elem) = find_element_in_part(part, drawing_id)
            && let Some(spec) = read_barcode_spec(elem)
        {
            return Self::from_spec_and_system(Some(drawing_id.0), spec, measurement_system);
        }
        Self::from_spec_and_system(None, BarcodeSpec::default(), measurement_system)
    }

    /// Replaces `preview_image` while queueing old GPU textures into `drops`.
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

    /// Switches symbology tab, adapting unmodified default payloads and extents in insert mode.
    pub fn select_symbology(&mut self, next: BarcodeSymbology) -> bool {
        if self.symbology == next {
            return false;
        }
        let prev = self.symbology;
        self.symbology = next;
        self.validation_error = None;
        if self.editing_drawing_id.is_none() {
            let trimmed = self.payload.trim();
            if trimmed.is_empty() || trimmed == barcode_default_payload(prev) {
                self.payload = barcode_default_payload(next).to_owned();
            }
            let unit = self.measurement_system.default_length_unit();
            let (pw, ph) = barcode_default_emu(prev);
            let def_w = format_length(pw as f64 / EMU_PER_PT, unit);
            let def_h = format_length(ph as f64 / EMU_PER_PT, unit);
            if self.width_pt_text == def_w && self.height_pt_text == def_h {
                let (nw, nh) = barcode_default_emu(next);
                self.width_pt_text = format_length(nw as f64 / EMU_PER_PT, unit);
                self.height_pt_text = format_length(nh as f64 / EMU_PER_PT, unit);
            }
        }
        true
    }

    pub(super) fn build_spec(&self, cat: &Catalog) -> Result<BarcodeSpec, String> {
        let unit = self.measurement_system.default_length_unit();
        let w_pt = parse_bounded_length_pt(&self.width_pt_text, unit, 18.0, 720.0, cat)?;
        let h_pt = parse_bounded_length_pt(&self.height_pt_text, unit, 18.0, 720.0, cat)?;
        let fg_hex = normalize_hex_rgb(&self.fg_hex_text)
            .map_err(|_| cat.translate("dialogs.validation.invalidColor"))?;
        let bg_hex = if self.transparent_bg {
            None
        } else {
            Some(
                normalize_hex_rgb(&self.bg_hex_text)
                    .map_err(|_| cat.translate("dialogs.validation.invalidColor"))?,
            )
        };
        let spec = BarcodeSpec {
            symbology: self.symbology,
            payload: self.payload.clone(),
            ec_level: self.ec_level,
            fg_hex,
            bg_hex,
            show_human_text: self.show_human_text,
            width_emu: (w_pt * EMU_PER_PT).round() as i64,
            height_emu: (h_pt * EMU_PER_PT).round() as i64,
        };
        spec.validate()
            .map_err(|_| cat.translate("dialogs.barcode.invalidPayload"))?;
        Ok(spec)
    }

    /// Renders offline SVG and rasterizes a live `vello_cpu` preview tile.
    pub fn render_preview_tile(
        &self,
        fonts: &rocx_fonts::FontRegistry,
        dark_canvas: bool,
        width_px: u32,
        height_px: u32,
        cat: &Catalog,
    ) -> Result<rocx_render::RgbaTile, String> {
        let spec = self.build_spec(cat)?;
        let svg = render_barcode_svg(&spec).map_err(|e| e.to_string())?;
        let w_px = width_px.max(16);
        let h_px = height_px.max(16);
        let w_pt = f64::from(w_px);
        let h_pt = f64::from(h_px);
        let mut list =
            rocx_paint_ir::PageDisplayList::new(0, w_pt, h_pt).map_err(|e| e.to_string())?;
        if dark_canvas || spec.bg_hex.is_none() {
            let bg = if dark_canvas {
                rocx_paint_ir::DARK_CANVAS_PAPER_RGBA
            } else {
                rocx_paint_ir::Rgba8::WHITE
            };
            let rect = kurbo::Rect::new(0.0, 0.0, w_pt, h_pt);
            list.push(rocx_paint_ir::DisplayCommand::FillPath {
                path: kurbo::Shape::to_path(&rect, 0.1),
                color: bg,
            });
        }
        let pad = 8.0;
        let inner_w = (w_pt - pad * 2.0).max(16.0);
        let inner_h = (h_pt - pad * 2.0).max(16.0);
        let aspect = (spec.width_emu as f64 / spec.height_emu.max(1) as f64).clamp(0.2, 5.0);
        let (draw_w, draw_h) = if inner_w / inner_h > aspect {
            (inner_h * aspect, inner_h)
        } else {
            (inner_w, inner_w / aspect)
        };
        let x0 = (w_pt - draw_w) * 0.5;
        let y0 = (h_pt - draw_h) * 0.5;
        let cmds = rocx_paint_ir::images::translate_svg_to_commands(
            svg.as_bytes(),
            kurbo::Rect::new(x0, y0, x0 + draw_w, y0 + draw_h),
            0.0,
            false,
            false,
        )
        .map_err(|e| e.to_string())?;
        list.commands.extend(cmds);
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
        fonts: &rocx_fonts::FontRegistry,
        dark_canvas: bool,
        width_px: u32,
        height_px: u32,
        cat: &Catalog,
        drops: &mut Vec<std::sync::Arc<gpui_kit::RenderImage>>,
    ) {
        match self.render_preview_tile(fonts, dark_canvas, width_px, height_px, cat) {
            Ok(tile) => match crate::tile_cache::rgba_tile_into_render_image(tile) {
                Ok(img) => {
                    self.preview_error = None;
                    self.replace_preview_image(Some(img), drops);
                }
                Err(err) => {
                    self.preview_error = Some(err.to_string());
                    self.replace_preview_image(None, drops);
                }
            },
            Err(err) => {
                self.preview_error = Some(err);
                self.replace_preview_image(None, drops);
            }
        }
    }

    /// Validates editor state and constructs `insert.barcode` or `barcode.update`.
    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let spec = self.build_spec(cat)?;
        let bg_json = match &spec.bg_hex {
            Some(bg) => Value::String(bg.clone()),
            None => Value::Null,
        };
        if let Some(did) = self.editing_drawing_id {
            return Ok(cmd_req(
                "barcode.update",
                json!({
                    "drawingId": did,
                    "symbology": symbology_id_str(spec.symbology),
                    "payload": spec.payload,
                    "ecLevel": ec_level_id_str(spec.ec_level),
                    "fgHex": spec.fg_hex,
                    "bgHex": bg_json,
                    "showHumanText": spec.show_human_text,
                    "widthEmu": spec.width_emu,
                    "heightEmu": spec.height_emu,
                }),
            ));
        }
        Ok(cmd_req(
            "insert.barcode",
            json!({
                "symbology": symbology_id_str(spec.symbology),
                "payload": spec.payload,
                "ecLevel": ec_level_id_str(spec.ec_level),
                "fgHex": spec.fg_hex,
                "bgHex": bg_json,
                "showHumanText": spec.show_human_text,
                "widthEmu": spec.width_emu,
                "heightEmu": spec.height_emu,
            }),
        ))
    }
}
