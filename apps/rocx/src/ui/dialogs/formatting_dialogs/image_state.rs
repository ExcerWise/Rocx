use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageDialogTab {
    #[default]
    SizeAndWrap,
    Crop,
    Metadata,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageDimensionUnit {
    Mm,
    #[default]
    Cm,
    Pt,
    Px,
    In,
}

impl ImageDimensionUnit {
    /// Maps this preset to the corresponding canonical [`LengthUnit`].
    #[must_use]
    pub const fn to_length_unit(self) -> LengthUnit {
        match self {
            Self::Mm => LengthUnit::Mm,
            Self::Cm => LengthUnit::Cm,
            Self::Pt => LengthUnit::Pt,
            Self::Px => LengthUnit::Px,
            Self::In => LengthUnit::In,
        }
    }

    /// Selects the OS default image dimension preset (`cm` for Metric, `in` for Imperial).
    #[must_use]
    pub const fn from_measurement_system(system: MeasurementSystem) -> Self {
        match system {
            MeasurementSystem::Metric => Self::Cm,
            MeasurementSystem::Imperial => Self::In,
        }
    }

    /// Canonical suffix displayed alongside formatted image dimensions.
    #[must_use]
    pub const fn suffix(self) -> &'static str {
        self.to_length_unit().suffix()
    }

    #[must_use]
    pub fn to_points(self, value: f64) -> f64 {
        self.to_length_unit().to_points(value)
    }

    #[must_use]
    pub fn convert_from_points(self, pt: f64) -> f64 {
        self.to_length_unit().from_points(pt)
    }

    #[must_use]
    pub fn min_value(self) -> f64 {
        match self {
            Self::Mm => 0.4,
            Self::Cm => 0.04,
            Self::Pt => 1.0,
            Self::Px => 1.33,
            Self::In => 0.015,
        }
    }

    #[must_use]
    pub fn max_value(self) -> f64 {
        match self {
            Self::Mm => 558.8,
            Self::Cm => 55.88,
            Self::Pt => 1584.0,
            Self::Px => 2112.0,
            Self::In => 22.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImageDialogState {
    pub tab: ImageDialogTab,
    pub is_shape: bool,
    pub unit: ImageDimensionUnit,
    pub drawing_id: Option<u64>,
    pub width_pt_text: String,
    pub height_pt_text: String,
    pub lock_aspect_ratio: bool,
    pub aspect_ratio: f64,
    pub wrap_mode: String,
    pub wrap_text: String,
    pub rotation_deg_text: String,
    pub flip_h: bool,
    pub flip_v: bool,
    pub crop_left_pct_text: String,
    pub crop_top_pct_text: String,
    pub crop_right_pct_text: String,
    pub crop_bottom_pct_text: String,
    pub alt_text: String,
    pub decorative: bool,
    pub title: String,
    pub hyperlink: String,
    pub validation_error: Option<String>,
}

impl Default for ImageDialogState {
    fn default() -> Self {
        Self {
            tab: ImageDialogTab::SizeAndWrap,
            is_shape: false,
            unit: ImageDimensionUnit::Cm,
            drawing_id: None,
            width_pt_text: "5.08 cm".to_owned(),
            height_pt_text: "5.08 cm".to_owned(),
            lock_aspect_ratio: true,
            aspect_ratio: 1.0,
            wrap_mode: "inline".to_owned(),
            wrap_text: "bothSides".to_owned(),
            rotation_deg_text: "0°".to_owned(),
            flip_h: false,
            flip_v: false,
            crop_left_pct_text: "0%".to_owned(),
            crop_top_pct_text: "0%".to_owned(),
            crop_right_pct_text: "0%".to_owned(),
            crop_bottom_pct_text: "0%".to_owned(),
            alt_text: String::new(),
            decorative: false,
            title: String::new(),
            hyperlink: String::new(),
            validation_error: None,
        }
    }
}

impl ImageDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        Self::from_session_with_system(session, MeasurementSystem::from_locale(session.locale()))
    }

    #[must_use]
    pub fn from_session_with_system(
        session: &EditorSession,
        measurement_system: MeasurementSystem,
    ) -> Self {
        let unit = ImageDimensionUnit::from_measurement_system(measurement_system);
        let len_unit = unit.to_length_unit();
        let mut out = Self {
            unit,
            width_pt_text: format_length(144.0, len_unit),
            height_pt_text: format_length(144.0, len_unit),
            ..Self::default()
        };
        let Some(drawing_id) = session.selection().selected_drawing() else {
            return out;
        };
        out.drawing_id = Some(drawing_id.0);
        let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
            return out;
        };
        let Some(drawing) = find_element_in_part(part, drawing_id) else {
            return out;
        };
        out.is_shape = rocx_commands::selected_drawing_is_shape(session);
        read_drawing_details(drawing, part, session.package(), &mut out);
        out
    }

    pub fn sync_aspect_ratio_from_current(&mut self) {
        let u = self.unit.to_length_unit();
        if let (Ok(w), Ok(h)) = (
            eval_length_pt(&self.width_pt_text, u),
            eval_length_pt(&self.height_pt_text, u),
        ) && w.is_finite()
            && h.is_finite()
            && w > 0.0
            && h > 0.0
        {
            self.aspect_ratio = w / h;
        }
    }

    pub fn set_unit(&mut self, next: ImageDimensionUnit) {
        if self.unit == next {
            return;
        }
        let cur_u = self.unit.to_length_unit();
        let w_pt = eval_length_pt(&self.width_pt_text, cur_u)
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(144.0);
        let h_pt = eval_length_pt(&self.height_pt_text, cur_u)
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(144.0);
        self.unit = next;
        let next_u = next.to_length_unit();
        self.width_pt_text = format_length(w_pt, next_u);
        self.height_pt_text = format_length(h_pt, next_u);
    }

    pub fn on_width_text_changed(&mut self, next_width: String) -> Option<String> {
        self.width_pt_text = next_width;
        if !self.lock_aspect_ratio || !self.aspect_ratio.is_finite() || self.aspect_ratio <= 0.0 {
            return None;
        }
        let u = self.unit.to_length_unit();
        let w_pt = eval_length_pt(&self.width_pt_text, u).ok()?;
        if !w_pt.is_finite() || w_pt <= 0.0 {
            return None;
        }
        let next_h = format_length(w_pt / self.aspect_ratio, u);
        self.height_pt_text = next_h.clone();
        Some(next_h)
    }

    pub fn on_height_text_changed(&mut self, next_height: String) -> Option<String> {
        self.height_pt_text = next_height;
        if !self.lock_aspect_ratio || !self.aspect_ratio.is_finite() || self.aspect_ratio <= 0.0 {
            return None;
        }
        let u = self.unit.to_length_unit();
        let h_pt = eval_length_pt(&self.height_pt_text, u).ok()?;
        if !h_pt.is_finite() || h_pt <= 0.0 {
            return None;
        }
        let next_w = format_length(h_pt * self.aspect_ratio, u);
        self.width_pt_text = next_w.clone();
        Some(next_w)
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let len_u = self.unit.to_length_unit();
        let w_pt = parse_bounded_length_pt(&self.width_pt_text, len_u, 1.0, 1584.0, cat)?;
        let h_pt = parse_bounded_length_pt(&self.height_pt_text, len_u, 1.0, 1584.0, cat)?;
        let rot_deg = parse_bounded_angle_deg(&self.rotation_deg_text, -360.0, 360.0, cat)?;

        let mut base = serde_json::Map::new();
        if let Some(id) = self.drawing_id {
            base.insert("drawingId".to_owned(), json!(id));
        }

        let mut resize = base.clone();
        resize.insert(
            "widthEmu".to_owned(),
            json!((w_pt * EMU_PER_PT).round() as i64),
        );
        resize.insert(
            "heightEmu".to_owned(),
            json!((h_pt * EMU_PER_PT).round() as i64),
        );

        let mut wrap = base.clone();
        wrap.insert("mode".to_owned(), json!(self.wrap_mode));
        wrap.insert("wrapText".to_owned(), json!(self.wrap_text));

        let mut transform = base.clone();
        transform.insert(
            "rotation60k".to_owned(),
            json!((rot_deg * 60_000.0).round() as i32),
        );
        transform.insert("flipH".to_owned(), json!(self.flip_h));
        transform.insert("flipV".to_owned(), json!(self.flip_v));

        let mut cmds = vec![
            cmd_req("image.resize", Value::Object(resize)),
            cmd_req("image.wrap", Value::Object(wrap)),
            cmd_req("image.transform", Value::Object(transform)),
        ];
        if self.is_shape {
            return Ok(cmds);
        }

        let cl = parse_bounded_percent(&self.crop_left_pct_text, 0.0, 99.0, cat)?;
        let ct = parse_bounded_percent(&self.crop_top_pct_text, 0.0, 99.0, cat)?;
        let cr = parse_bounded_percent(&self.crop_right_pct_text, 0.0, 99.0, cat)?;
        let cb = parse_bounded_percent(&self.crop_bottom_pct_text, 0.0, 99.0, cat)?;

        let link = self.hyperlink.trim();
        let safe_link = if link.is_empty() {
            Value::Null
        } else {
            let safe = validate_safe_hyperlink_str(link, cat)?;
            Value::String(safe)
        };

        let mut crop = base.clone();
        crop.insert("left".to_owned(), json!((cl * 1000.0).round() as i32));
        crop.insert("top".to_owned(), json!((ct * 1000.0).round() as i32));
        crop.insert("right".to_owned(), json!((cr * 1000.0).round() as i32));
        crop.insert("bottom".to_owned(), json!((cb * 1000.0).round() as i32));

        let mut meta = base;
        meta.insert("altText".to_owned(), json!(self.alt_text.trim()));
        meta.insert("decorative".to_owned(), json!(self.decorative));
        meta.insert("title".to_owned(), json!(self.title.trim()));
        meta.insert("hyperlink".to_owned(), safe_link);

        cmds.push(cmd_req("image.crop", Value::Object(crop)));
        cmds.push(cmd_req("image.altText", Value::Object(meta)));
        Ok(cmds)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressImageDialogState {
    pub preset: ImageCompressionPreset,
    pub custom_ppi_text: String,
    pub jpeg_quality_text: String,
    pub format: ImageCompressionFormat,
    pub delete_cropped_areas: bool,
    pub apply_only_to_selected: bool,
    pub has_selected_drawing: bool,
    pub preview: Option<ImageCompressPreview>,
    pub validation_error: Option<String>,
}

impl Default for CompressImageDialogState {
    fn default() -> Self {
        Self {
            preset: ImageCompressionPreset::Web150,
            custom_ppi_text: "150".to_owned(),
            jpeg_quality_text: "85".to_owned(),
            format: ImageCompressionFormat::Auto,
            delete_cropped_areas: false,
            apply_only_to_selected: false,
            has_selected_drawing: false,
            preview: None,
            validation_error: None,
        }
    }
}

impl CompressImageDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let has_selected_drawing = session.selection().selected_drawing().is_some();
        let mut st = Self {
            has_selected_drawing,
            apply_only_to_selected: has_selected_drawing,
            ..Self::default()
        };
        st.refresh_preview(session);
        st
    }

    pub fn apply_jxl_rate(&mut self, quality: u8) {
        self.jpeg_quality_text = quality.to_string();
        self.validation_error = None;
    }

    pub fn plan_options(&self, cat: &Catalog) -> Result<ImageCompressPlanOptions, String> {
        let quality = parse_bounded_usize(&self.jpeg_quality_text, 10, 100, cat)?;
        let custom_ppi = if self.preset == ImageCompressionPreset::Custom {
            let ppi = parse_bounded_usize(&self.custom_ppi_text, 1, 2400, cat)?;
            Some(u16::try_from(ppi).unwrap_or(2400))
        } else {
            None
        };
        let quality_u8 = u8::try_from(quality).unwrap_or(85);
        Ok(ImageCompressPlanOptions {
            preset: self.preset,
            custom_ppi,
            jpeg_quality: quality_u8,
            jxl_quality: (self.format == ImageCompressionFormat::Jxl).then_some(quality_u8),
            format: self.format,
            delete_cropped_areas: self.delete_cropped_areas,
            apply_to_all: !self.apply_only_to_selected,
        })
    }

    pub fn refresh_preview(&mut self, session: &EditorSession) {
        let cat = rocx_i18n::catalog(session.locale());
        self.preview = self
            .plan_options(cat)
            .ok()
            .and_then(|opts| preview_image_compression(session, opts).ok());
    }

    #[must_use]
    pub fn format_preview_banner(&self, cat: &Catalog) -> String {
        match self.preview {
            Some(p) if p.target_count > 0 && p.saved_bytes() > 0 => {
                let after = format_byte_count(p.compressed_bytes);
                let saved = format_byte_count(p.saved_bytes());
                let pct = if p.original_bytes > 0 {
                    ((p.saved_bytes() as u128 * 100) / (p.original_bytes as u128)).min(100)
                } else {
                    0
                };
                fmt_key(
                    cat,
                    "dialogs.compressImage.previewSavings",
                    &[
                        ("after", &after),
                        ("saved", &saved),
                        ("percent", &pct.to_string()),
                    ],
                )
            }
            _ => cat.translate("dialogs.compressImage.noSavings"),
        }
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let opts = self.plan_options(cat)?;
        let preset_str = match opts.preset {
            ImageCompressionPreset::Print220 => "print220",
            ImageCompressionPreset::Web150 => "web150",
            ImageCompressionPreset::Email96 => "email96",
            ImageCompressionPreset::Custom => "custom",
        };
        let format_str = match opts.format {
            ImageCompressionFormat::Auto => "auto",
            ImageCompressionFormat::Jpeg => "jpeg",
            ImageCompressionFormat::Png => "png",
            ImageCompressionFormat::Jxl => "jxl",
        };
        let mut params = serde_json::Map::new();
        params.insert("preset".to_owned(), json!(preset_str));
        if let Some(ppi) = opts.custom_ppi {
            params.insert("targetPpi".to_owned(), json!(ppi));
        }
        params.insert("jpegQuality".to_owned(), json!(opts.jpeg_quality));
        if opts.format == ImageCompressionFormat::Jxl {
            params.insert("jxlQuality".to_owned(), json!(opts.effective_jxl_quality()));
        }
        params.insert("format".to_owned(), json!(format_str));
        params.insert(
            "deleteCroppedAreas".to_owned(),
            json!(opts.delete_cropped_areas),
        );
        params.insert("applyToAll".to_owned(), json!(opts.apply_to_all));
        Ok(vec![cmd_req("image.compress", Value::Object(params))])
    }
}
