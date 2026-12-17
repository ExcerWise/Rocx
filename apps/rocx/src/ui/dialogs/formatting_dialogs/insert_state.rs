use super::*;

/// Paste fidelity option selectable in the Paste Special modal dialog.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PasteSpecialMode {
    /// Keep original fonts, colors, sizes, and styles (`"keepSource"`).
    KeepSource = 0,
    /// Keep emphasis, links, and tables while matching destination formatting (`"mergeFormatting"`).
    #[default]
    MergeFormatting = 1,
    /// Strip formatting and insert plain text (`"plainText"`).
    PlainText = 2,
}

impl PasteSpecialMode {
    /// Returns the wire mode string passed to `edit.paste`.
    #[must_use]
    pub const fn wire_str(self) -> &'static str {
        match self {
            Self::KeepSource => "keepSource",
            Self::MergeFormatting => "mergeFormatting",
            Self::PlainText => "plainText",
        }
    }

    /// Returns the localization key for the option title.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::KeepSource => "pasteSpecial.keepSource",
            Self::MergeFormatting => "pasteSpecial.mergeFormatting",
            Self::PlainText => "pasteSpecial.keepTextOnly",
        }
    }

    /// Returns the localization key for the option description.
    #[must_use]
    pub const fn desc_key(self) -> &'static str {
        match self {
            Self::KeepSource => "pasteSpecial.keepSourceDesc",
            Self::MergeFormatting => "pasteSpecial.mergeFormattingDesc",
            Self::PlainText => "pasteSpecial.keepTextOnlyDesc",
        }
    }

    /// Returns the Lucide icon name for this option.
    #[must_use]
    pub const fn icon_name(self) -> IconName {
        match self {
            Self::KeepSource => IconName::ClipboardPaste,
            Self::MergeFormatting => IconName::ClipboardList,
            Self::PlainText => IconName::ClipboardType,
        }
    }

    /// Maps a persisted [`crate::profile::DefaultPasteMode`] to the Paste Special selection.
    #[must_use]
    pub const fn from_default(mode: crate::profile::DefaultPasteMode) -> Self {
        match mode {
            crate::profile::DefaultPasteMode::KeepSourceFormatting => Self::KeepSource,
            crate::profile::DefaultPasteMode::MergeFormatting => Self::MergeFormatting,
            crate::profile::DefaultPasteMode::KeepTextOnly => Self::PlainText,
        }
    }

    /// Converts this Paste Special selection to [`crate::profile::DefaultPasteMode`].
    #[must_use]
    pub const fn to_default_paste_mode(self) -> crate::profile::DefaultPasteMode {
        match self {
            Self::KeepSource => crate::profile::DefaultPasteMode::KeepSourceFormatting,
            Self::MergeFormatting => crate::profile::DefaultPasteMode::MergeFormatting,
            Self::PlainText => crate::profile::DefaultPasteMode::KeepTextOnly,
        }
    }
}

/// Dialog state backing [`crate::state::ActiveDialog::PasteSpecial`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PasteSpecialDialogState {
    pub mode: PasteSpecialMode,
    pub use_as_default: bool,
    pub validation_error: Option<String>,
}

impl PasteSpecialDialogState {
    /// Initializes Paste Special from saved settings: preselects `last_selected` when present
    /// (falling back to `default_mode`) and checks `use_as_default` when `has_custom_default` is set.
    #[must_use]
    pub const fn from_saved(
        default_mode: crate::profile::DefaultPasteMode,
        last_selected: Option<crate::profile::DefaultPasteMode>,
        has_custom_default: bool,
    ) -> Self {
        let selected = match last_selected {
            Some(mode) => mode,
            None => default_mode,
        };
        Self {
            mode: PasteSpecialMode::from_default(selected),
            use_as_default: has_custom_default,
            validation_error: None,
        }
    }

    /// Initializes Paste Special with the saved default paste mode (with `use_as_default` unchecked).
    #[must_use]
    pub const fn from_default(default_mode: crate::profile::DefaultPasteMode) -> Self {
        Self::from_saved(default_mode, None, false)
    }

    /// Builds the `edit.paste` command request for the selected [`PasteSpecialMode`].
    pub fn to_command(&self) -> Result<CommandRequest, String> {
        Ok(cmd_req(
            "edit.paste",
            json!({ "mode": self.mode.wire_str() }),
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InsertTableSizeMode {
    #[default]
    AutoFitWindow,
    FixedWidth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InsertTableBorderPreset {
    #[default]
    All,
    Box,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertTableDialogState {
    pub rows_text: String,
    pub cols_text: String,
    pub size_mode: InsertTableSizeMode,
    pub width_pt_text: String,
    pub measurement_system: MeasurementSystem,
    pub alignment: String,
    pub border_preset: InsertTableBorderPreset,
    pub border_style: String,
    pub border_color_hex: String,
}

impl Default for InsertTableDialogState {
    fn default() -> Self {
        Self::from_system(MeasurementSystem::Metric)
    }
}

impl InsertTableDialogState {
    #[must_use]
    pub fn from_system(sys: MeasurementSystem) -> Self {
        Self {
            rows_text: "3".to_owned(),
            cols_text: "3".to_owned(),
            size_mode: InsertTableSizeMode::AutoFitWindow,
            width_pt_text: format_length(468.0, sys.default_length_unit()),
            measurement_system: sys,
            alignment: "left".to_owned(),
            border_preset: InsertTableBorderPreset::All,
            border_style: "single".to_owned(),
            border_color_hex: "000000".to_owned(),
        }
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let rows = parse_bounded_usize(&self.rows_text, 1, 64, cat)?;
        let cols = parse_bounded_usize(&self.cols_text, 1, 32, cat)?;
        let mut params = json!({ "rows": rows, "cols": cols });
        if self.size_mode == InsertTableSizeMode::FixedWidth {
            let width_pt = parse_bounded_length_pt(
                &self.width_pt_text,
                self.measurement_system.default_length_unit(),
                36.0,
                2160.0,
                cat,
            )?;
            let total_twips = (width_pt * TWIPS_PER_PT).round().max(360.0) as i32;
            let per_col = (total_twips / cols as i32).max(180);
            params["columnWidthsTwips"] = json!(vec![per_col; cols]);
        }
        Ok(cmd_req("table.insert", params))
    }

    pub fn to_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let insert_cmd = self.to_command(cat)?;
        let (width_val, width_unit, auto_fit) = match self.size_mode {
            InsertTableSizeMode::AutoFitWindow => (5000_i32, "pct", true),
            InsertTableSizeMode::FixedWidth => {
                let width_pt = parse_bounded_length_pt(
                    &self.width_pt_text,
                    self.measurement_system.default_length_unit(),
                    36.0,
                    2160.0,
                    cat,
                )?;
                let total_twips = (width_pt * TWIPS_PER_PT).round().max(360.0) as i32;
                (total_twips, "dxa", false)
            }
        };
        let color = if self.border_preset == InsertTableBorderPreset::None {
            "auto".to_owned()
        } else {
            normalize_hex_or_auto(&self.border_color_hex, true, cat)?
                .unwrap_or_else(|| "auto".to_owned())
        };
        let style = if self.border_style.is_empty() {
            "single"
        } else {
            self.border_style.as_str()
        };
        let borders: Vec<Value> = ["top", "left", "bottom", "right", "insideH", "insideV"]
            .into_iter()
            .map(|edge| {
                let is_inside = matches!(edge, "insideH" | "insideV");
                let val = match self.border_preset {
                    InsertTableBorderPreset::All => style,
                    InsertTableBorderPreset::Box => {
                        if is_inside {
                            "none"
                        } else {
                            style
                        }
                    }
                    InsertTableBorderPreset::None => "none",
                };
                if val == "none" {
                    json!({ "edge": edge, "val": "none" })
                } else {
                    json!({
                        "edge": edge,
                        "val": val,
                        "sizeEighthsPt": 4,
                        "spacePt": 0,
                        "color": color,
                    })
                }
            })
            .collect();
        let props_cmd = cmd_req(
            "table.advancedProperties",
            json!({
                "alignment": self.alignment,
                "autoFit": auto_fit,
                "widthVal": width_val,
                "widthUnit": width_unit,
                "borders": borders,
            }),
        );
        Ok(vec![insert_cmd, props_cmd])
    }
}

#[derive(Debug, Clone, Default)]
pub struct InsertSpecialDialogsState;

impl InsertSpecialDialogsState {
    pub fn validate_hyperlink_url(
        raw: &str,
        cat: &Catalog,
    ) -> Result<Option<SafeClickLink>, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        resolve_safe_click_link(trimmed)
            .map(Some)
            .ok_or_else(|| cat.translate("hyperlink.unsafeScheme"))
    }
}
