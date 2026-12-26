use super::*;

impl ImageSidebarModel {
    /// Reads the currently selected drawing from `session`, returning `None` when no drawing is selected.
    #[must_use]
    pub fn from_session(
        session: &EditorSession,
        measurement_system: MeasurementSystem,
    ) -> Option<Self> {
        let drawing_id = session.selection().selected_drawing()?;
        let part = story_part_ref(session.package(), session.selection().story())?;
        let drawing = find_element_in_part(part, drawing_id)?;
        let attrs = collect_drawing_attrs(drawing);
        let width_emu = attrs.width_emu.filter(|w| *w > 0)?;
        let height_emu = attrs.height_emu.filter(|h| *h > 0)?;

        let pkg = session.package();
        let natural_size_pt = attrs
            .svg_rid
            .as_deref()
            .and_then(|rid| resolve_rel_natural_size_pt(pkg, &part.part_id, rid))
            .or_else(|| {
                attrs
                    .raster_rid
                    .as_deref()
                    .and_then(|rid| resolve_rel_natural_size_pt(pkg, &part.part_id, rid))
            });

        let enclosing_para_id = find_enclosing_paragraph(&part.root, drawing_id, None);
        let section_bounds_pt = resolve_section_content_size_pt(pkg, enclosing_para_id);
        let wrap_style = if !attrs.is_anchor {
            ImageWrapStyle::Inline
        } else {
            attrs.wrap_style.unwrap_or(ImageWrapStyle::Square)
        };

        let decorative = read_drawing_decorative(drawing);
        let effects = read_drawing_effects(drawing);
        Some(Self {
            drawing_id,
            width_emu,
            height_emu,
            natural_size_pt,
            section_bounds_pt,
            opacity_pct: attrs.opacity_pct.unwrap_or(100),
            rotation_60k: attrs.rotation_60k,
            flip_h: attrs.flip_h,
            flip_v: attrs.flip_v,
            wrap_style,
            crop: attrs.crop,
            alt_text: attrs.alt_text.unwrap_or_default(),
            decorative,
            effects,
            measurement_system,
        })
    }

    /// Formats the drawing width in `measurement_system`'s default linear unit (`cm` or `in`).
    #[must_use]
    pub fn formatted_width(&self) -> String {
        format_length(
            self.width_emu as f64 / EMU_PER_PT,
            self.measurement_system.default_length_unit(),
        )
    }

    /// Formats the drawing height in `measurement_system`'s default linear unit (`cm` or `in`).
    #[must_use]
    pub fn formatted_height(&self) -> String {
        format_length(
            self.height_emu as f64 / EMU_PER_PT,
            self.measurement_system.default_length_unit(),
        )
    }

    /// Formats the current opacity percentage (`"100 %"`).
    #[must_use]
    pub fn formatted_opacity(&self) -> String {
        format!("{} %", self.opacity_pct)
    }

    /// Parses user-entered opacity percentage (`"50"`, `"50%"`, `"50 %"`), clamping `0..=100`.
    #[must_use]
    pub fn parse_opacity_input(raw: &str) -> Option<i32> {
        let trimmed = raw.trim().trim_end_matches('%').trim();
        let val: f64 = trimmed.parse().ok()?;
        if !val.is_finite() || val < 0.0 || val > 100.0 {
            return None;
        }
        Some(val.round().clamp(0.0, 100.0) as i32)
    }

    /// Builds an `image.resize` command after editing Width (`edit_width = true`) or Height.
    #[must_use]
    pub fn dimension_change_command(
        &self,
        edit_width: bool,
        raw_text: &str,
        lock_aspect: bool,
    ) -> Option<CommandRequest> {
        let unit = self.measurement_system.default_length_unit();
        let parsed_pt = eval_length_pt(raw_text, unit).ok()?;
        if !parsed_pt.is_finite() || !(MIN_DIM_PT..=MAX_DIM_PT).contains(&parsed_pt) {
            return None;
        }
        let ratio = if self.height_emu > 0 {
            self.width_emu as f64 / self.height_emu as f64
        } else {
            1.0
        };
        let cur_w_pt = self.width_emu as f64 / EMU_PER_PT;
        let cur_h_pt = self.height_emu as f64 / EMU_PER_PT;
        let (new_w_pt, new_h_pt) = match (edit_width, lock_aspect) {
            (true, true) => (parsed_pt, (parsed_pt / ratio).clamp(MIN_DIM_PT, MAX_DIM_PT)),
            (true, false) => (parsed_pt, cur_h_pt),
            (false, true) => ((parsed_pt * ratio).clamp(MIN_DIM_PT, MAX_DIM_PT), parsed_pt),
            (false, false) => (cur_w_pt, parsed_pt),
        };
        Some(build_cmd(
            "image.resize",
            json!({
                "drawingId": self.drawing_id.0,
                "widthEmu": pt_to_emu(new_w_pt),
                "heightEmu": pt_to_emu(new_h_pt),
            }),
        ))
    }

    /// Builds an `image.resize` command restoring physical 100% size (respecting active crop).
    #[must_use]
    pub fn actual_size_command(&self) -> Option<CommandRequest> {
        let (nw_pt, nh_pt) = self.natural_size_pt?;
        let vis_w = (1.0 - self.crop.left - self.crop.right).clamp(0.01, 1.0);
        let vis_h = (1.0 - self.crop.top - self.crop.bottom).clamp(0.01, 1.0);
        let target_w = (nw_pt * vis_w).clamp(MIN_DIM_PT, MAX_DIM_PT);
        let target_h = (nh_pt * vis_h).clamp(MIN_DIM_PT, MAX_DIM_PT);
        Some(build_cmd(
            "image.resize",
            json!({
                "drawingId": self.drawing_id.0,
                "widthEmu": pt_to_emu(target_w),
                "heightEmu": pt_to_emu(target_h),
            }),
        ))
    }

    /// Builds an `image.resize` command fitting the current aspect ratio into the active margin/column bounds.
    #[must_use]
    pub fn fit_to_margin_command(&self) -> CommandRequest {
        let cur_w = (self.width_emu as f64 / EMU_PER_PT).max(1.0);
        let cur_h = (self.height_emu as f64 / EMU_PER_PT).max(1.0);
        let (fit_w, fit_h) = fit_image_size_to_bounds_pt(
            cur_w,
            cur_h,
            self.section_bounds_pt.column_width_pt,
            self.section_bounds_pt.margin_height_pt,
            true,
        );
        build_cmd(
            "image.resize",
            json!({
                "drawingId": self.drawing_id.0,
                "widthEmu": pt_to_emu(fit_w),
                "heightEmu": pt_to_emu(fit_h),
            }),
        )
    }

    /// Builds an `image.opacity` command clamped to `0..=100%`, optionally grouped for undo.
    #[must_use]
    pub fn opacity_command(&self, pct: i32, history_group: Option<u64>) -> CommandRequest {
        let clamped = pct.clamp(0, 100);
        let mut params = json!({
            "drawingId": self.drawing_id.0,
            "opacity1000": clamped * 1000,
        });
        if let Some(group) = history_group
            && let Some(obj) = params.as_object_mut()
        {
            obj.insert("historyGroup".to_owned(), json!(group));
        }
        build_cmd("image.opacity", params)
    }

    /// Returns the normalized rotation angle in `[0.0, 360.0)` degrees.
    #[must_use]
    pub fn rotation_deg(&self) -> f64 {
        rocx_app_core::canvas_interaction::normalize_rotation_deg(
            f64::from(self.rotation_60k) / 60_000.0,
        )
    }

    /// Formats the current rotation angle (`"0°"`, `"45°"`, `"12.5°"`).
    #[must_use]
    pub fn formatted_rotation(&self) -> String {
        let deg = self.rotation_deg();
        if (deg - deg.round()).abs() < 0.05 {
            format!("{}°", (deg.round() as i32).rem_euclid(360))
        } else {
            format!("{deg:.1}°")
        }
    }

    /// Parses user-entered rotation degrees (`"37"`, `"37.5°"`, `"-15 deg"`), normalizing to `[0, 360)`.
    #[must_use]
    pub fn parse_rotation_input(raw: &str) -> Option<f64> {
        let trimmed = raw.trim();
        let without_deg = if let Some(s) = trimmed.strip_suffix('°') {
            s.trim()
        } else if trimmed.len() >= 3 && trimmed[trimmed.len() - 3..].eq_ignore_ascii_case("deg") {
            trimmed[..trimmed.len() - 3].trim()
        } else {
            trimmed
        };
        let val: f64 = without_deg.parse().ok()?;
        if !val.is_finite() || !(-3600.0..=3600.0).contains(&val) {
            return None;
        }
        Some(rocx_app_core::canvas_interaction::normalize_rotation_deg(
            val,
        ))
    }

    /// Builds an `image.transform` command setting an arbitrary rotation angle in degrees.
    #[must_use]
    pub fn rotation_command(&self, deg: f64, history_group: Option<u64>) -> CommandRequest {
        let rotation_60k = rocx_app_core::canvas_interaction::rotation_deg_to_60k(deg);
        let mut params = json!({
            "drawingId": self.drawing_id.0,
            "rotation60k": rotation_60k,
        });
        if let Some(group) = history_group
            && let Some(obj) = params.as_object_mut()
        {
            obj.insert("historyGroup".to_owned(), json!(group));
        }
        build_cmd("image.transform", params)
    }

    /// Builds an `image.transform` command stepping rotation by `delta_deg`, or snapping to the
    /// next/previous 5° multiple when `snap_5_deg` (`Ctrl`) is held.
    #[must_use]
    pub fn step_rotation_command(&self, delta_deg: f64, snap_5_deg: bool) -> CommandRequest {
        let cur = self.rotation_deg();
        let step = rocx_app_core::canvas_interaction::ROTATION_SNAP_STEP_DEG;
        let next = if snap_5_deg {
            if delta_deg > 0.0 {
                let idx = (cur / step + 1e-6).floor() + 1.0;
                idx * step
            } else if delta_deg < 0.0 {
                let idx = (cur / step - 1e-6).ceil() - 1.0;
                idx * step
            } else {
                cur
            }
        } else {
            cur + delta_deg
        };
        self.rotation_command(next, None)
    }

    /// Builds an `image.transform` command rotating ±90° modulo 360°.
    #[must_use]
    pub fn rotate_90_command(&self, clockwise: bool) -> CommandRequest {
        let delta = if clockwise {
            QUARTER_TURN_60K
        } else {
            -QUARTER_TURN_60K
        };
        let next_rot = (self.rotation_60k + delta).rem_euclid(FULL_CIRCLE_60K);
        build_cmd(
            "image.transform",
            json!({
                "drawingId": self.drawing_id.0,
                "rotation60k": next_rot,
            }),
        )
    }

    /// Builds an `image.transform` command toggling horizontal or vertical flip.
    #[must_use]
    pub fn flip_command(&self, horizontal: bool) -> CommandRequest {
        if horizontal {
            build_cmd(
                "image.transform",
                json!({
                    "drawingId": self.drawing_id.0,
                    "flipH": !self.flip_h,
                }),
            )
        } else {
            build_cmd(
                "image.transform",
                json!({
                    "drawingId": self.drawing_id.0,
                    "flipV": !self.flip_v,
                }),
            )
        }
    }

    /// Builds an `image.wrap` command for `style`.
    #[must_use]
    pub fn wrap_command(&self, style: ImageWrapStyle) -> CommandRequest {
        build_cmd(
            "image.wrap",
            json!({
                "drawingId": self.drawing_id.0,
                "mode": style.wire_mode(),
            }),
        )
    }

    /// Builds an `image.altText` command toggling `<adec:decorative>`.
    #[must_use]
    pub fn decorative_command(&self, decorative: bool) -> CommandRequest {
        build_cmd(
            "image.altText",
            json!({
                "drawingId": self.drawing_id.0,
                "decorative": decorative,
            }),
        )
    }

    /// Builds an `image.altText` command updating `wp:docPr/@descr`.
    #[must_use]
    pub fn alt_text_command(&self, alt_text: &str) -> CommandRequest {
        build_cmd(
            "image.altText",
            json!({
                "drawingId": self.drawing_id.0,
                "altText": alt_text.trim(),
            }),
        )
    }

    /// Builds a partial `image.effects` command with optional undo coalescing `historyGroup`.
    #[must_use]
    pub fn effect_patch_command(
        &self,
        mut patch: serde_json::Map<String, serde_json::Value>,
        history_group: Option<u64>,
    ) -> CommandRequest {
        patch.insert("drawingId".to_owned(), json!(self.drawing_id.0));
        if let Some(group) = history_group {
            patch.insert("historyGroup".to_owned(), json!(group));
        }
        build_cmd("image.effects", serde_json::Value::Object(patch))
    }

    /// Builds an `image.effects` command selecting `mode`.
    #[must_use]
    pub fn color_mode_command(&self, mode: ImageColorMode) -> CommandRequest {
        let mut patch = serde_json::Map::new();
        patch.insert("colorMode".to_owned(), json!(mode.as_id_str()));
        self.effect_patch_command(patch, None)
    }

    /// Builds an `image.effects` command resetting all filters back to identity.
    #[must_use]
    pub fn reset_effects_command(&self) -> CommandRequest {
        build_cmd(
            "image.effects",
            json!({
                "drawingId": self.drawing_id.0,
                "reset": true,
            }),
        )
    }

    /// Builds `[image.crop, image.resize]` to crop centered to `ratio_w:ratio_h` without distortion.
    #[must_use]
    pub fn crop_aspect_commands(&self, ratio_w: f64, ratio_h: f64) -> Vec<CommandRequest> {
        if !ratio_w.is_finite() || !ratio_h.is_finite() || ratio_w <= 0.0 || ratio_h <= 0.0 {
            return Vec::new();
        }
        let target_ratio = ratio_w / ratio_h;
        let cur_w_pt = (self.width_emu as f64 / EMU_PER_PT).max(1.0);
        let cur_h_pt = (self.height_emu as f64 / EMU_PER_PT).max(1.0);
        let (src_w, src_h) = self.natural_size_pt.unwrap_or((cur_w_pt, cur_h_pt));
        let src_ratio = (src_w / src_h.max(1e-6)).max(1e-6);

        let (left, top, right, bottom) = if src_ratio > target_ratio {
            let vis_w = (target_ratio / src_ratio).clamp(0.01, 1.0);
            let trim = ((1.0 - vis_w) * 50_000.0).round() as i32;
            (trim, 0, trim, 0)
        } else {
            let vis_h = (src_ratio / target_ratio).clamp(0.01, 1.0);
            let trim = ((1.0 - vis_h) * 50_000.0).round() as i32;
            (0, trim, 0, trim)
        };

        let cand_h = cur_w_pt / target_ratio;
        let (new_w_pt, new_h_pt) = if cand_h <= cur_h_pt {
            (cur_w_pt, cand_h.max(MIN_DIM_PT))
        } else {
            ((cur_h_pt * target_ratio).max(MIN_DIM_PT), cur_h_pt)
        };

        vec![
            build_cmd(
                "image.crop",
                json!({
                    "drawingId": self.drawing_id.0,
                    "left": left,
                    "top": top,
                    "right": right,
                    "bottom": bottom,
                }),
            ),
            build_cmd(
                "image.resize",
                json!({
                    "drawingId": self.drawing_id.0,
                    "widthEmu": pt_to_emu(new_w_pt),
                    "heightEmu": pt_to_emu(new_h_pt),
                }),
            ),
        ]
    }

    /// Builds `image.crop` resetting all edges to zero, plus proportional `image.resize` when natural size is known.
    #[must_use]
    pub fn reset_crop_commands(&self) -> Vec<CommandRequest> {
        let mut cmds = vec![build_cmd(
            "image.crop",
            json!({
                "drawingId": self.drawing_id.0,
                "left": 0,
                "top": 0,
                "right": 0,
                "bottom": 0,
            }),
        )];
        if let Some((nw_pt, nh_pt)) = self.natural_size_pt
            && nw_pt > 0.0
            && nh_pt > 0.0
        {
            let target_w = (self.width_emu as f64 / EMU_PER_PT)
                .clamp(MIN_DIM_PT, self.section_bounds_pt.column_width_pt);
            let target_h = target_w * (nh_pt / nw_pt);
            let (fit_w, fit_h) = fit_image_size_to_bounds_pt(
                target_w,
                target_h,
                self.section_bounds_pt.column_width_pt,
                self.section_bounds_pt.margin_height_pt,
                false,
            );
            cmds.push(build_cmd(
                "image.resize",
                json!({
                    "drawingId": self.drawing_id.0,
                    "widthEmu": pt_to_emu(fit_w),
                    "heightEmu": pt_to_emu(fit_h),
                }),
            ));
        }
        cmds
    }
}
