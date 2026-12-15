#![forbid(unsafe_code)]

//! User-facing feature groups, onboarding presets, and UI visibility mappings.
//!
//! Controls which optional UI entry points (Ribbon tabs/groups/slots, Classic menus/toolbars,
//! context menus, status bar widgets, dialogs, side panes, KeyTips, and shortcuts) are exposed
//! without ever removing underlying OOXML engine support when opening existing documents.

use gpui_kit::assets::IconName;
use serde::{Deserialize, Serialize};

use crate::state::{ActiveDialog, ActivePanel};
use crate::ui::dialogs::shell_dialogs::{GoToTargetKind, SymbolCategory};
use crate::ui::object_navigator::NavigatorObjectKind;

const fn default_true() -> bool {
    true
}

/// Optional UI feature groups toggled during first-run onboarding and in `Settings -> Features`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FeatureGroup {
    Scientific = 0,
    LargeDocuments = 1,
    MultiLanguage = 2,
    AdvancedTables = 3,
    Forms = 4,
    Math = 5,
    SmartGraphics = 6,
    Reviewing = 7,
    SecurityPrivacy = 8,
    ShapesAndObjects = 9,
    DesignAndBackground = 10,
    DesktopPublishing = 11,
    StylesAndTemplates = 12,
    MultiFormatExport = 13,
}

impl FeatureGroup {
    /// All 14 feature groups in deterministic display order.
    pub const ALL: [Self; 14] = [
        Self::Scientific,
        Self::LargeDocuments,
        Self::MultiLanguage,
        Self::AdvancedTables,
        Self::Forms,
        Self::Math,
        Self::SmartGraphics,
        Self::Reviewing,
        Self::SecurityPrivacy,
        Self::ShapesAndObjects,
        Self::DesignAndBackground,
        Self::DesktopPublishing,
        Self::StylesAndTemplates,
        Self::MultiFormatExport,
    ];

    /// Localization key for the group's display name.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Scientific => "features.group.scientific.name",
            Self::LargeDocuments => "features.group.largeDocuments.name",
            Self::MultiLanguage => "features.group.multiLanguage.name",
            Self::AdvancedTables => "features.group.advancedTables.name",
            Self::Forms => "features.group.forms.name",
            Self::Math => "features.group.math.name",
            Self::SmartGraphics => "features.group.smartGraphics.name",
            Self::Reviewing => "features.group.reviewing.name",
            Self::SecurityPrivacy => "features.group.securityPrivacy.name",
            Self::ShapesAndObjects => "features.group.shapesAndObjects.name",
            Self::DesignAndBackground => "features.group.designAndBackground.name",
            Self::DesktopPublishing => "features.group.desktopPublishing.name",
            Self::StylesAndTemplates => "features.group.stylesAndTemplates.name",
            Self::MultiFormatExport => "features.group.multiFormatExport.name",
        }
    }

    /// Localization key for the concise feature list description.
    #[must_use]
    pub const fn description_key(self) -> &'static str {
        match self {
            Self::Scientific => "features.group.scientific.desc",
            Self::LargeDocuments => "features.group.largeDocuments.desc",
            Self::MultiLanguage => "features.group.multiLanguage.desc",
            Self::AdvancedTables => "features.group.advancedTables.desc",
            Self::Forms => "features.group.forms.desc",
            Self::Math => "features.group.math.desc",
            Self::SmartGraphics => "features.group.smartGraphics.desc",
            Self::Reviewing => "features.group.reviewing.desc",
            Self::SecurityPrivacy => "features.group.securityPrivacy.desc",
            Self::ShapesAndObjects => "features.group.shapesAndObjects.desc",
            Self::DesignAndBackground => "features.group.designAndBackground.desc",
            Self::DesktopPublishing => "features.group.desktopPublishing.desc",
            Self::StylesAndTemplates => "features.group.stylesAndTemplates.desc",
            Self::MultiFormatExport => "features.group.multiFormatExport.desc",
        }
    }

    /// Localization key for the plain-language onboarding question.
    #[must_use]
    pub const fn question_key(self) -> &'static str {
        match self {
            Self::Scientific => "features.group.scientific.question",
            Self::LargeDocuments => "features.group.largeDocuments.question",
            Self::MultiLanguage => "features.group.multiLanguage.question",
            Self::AdvancedTables => "features.group.advancedTables.question",
            Self::Forms => "features.group.forms.question",
            Self::Math => "features.group.math.question",
            Self::SmartGraphics => "features.group.smartGraphics.question",
            Self::Reviewing => "features.group.reviewing.question",
            Self::SecurityPrivacy => "features.group.securityPrivacy.question",
            Self::ShapesAndObjects => "features.group.shapesAndObjects.question",
            Self::DesignAndBackground => "features.group.designAndBackground.question",
            Self::DesktopPublishing => "features.group.desktopPublishing.question",
            Self::StylesAndTemplates => "features.group.stylesAndTemplates.question",
            Self::MultiFormatExport => "features.group.multiFormatExport.question",
        }
    }

    /// Bundled Lucide icon representing this feature group.
    #[must_use]
    pub const fn icon(self) -> IconName {
        match self {
            Self::Scientific => IconName::BookOpen,
            Self::LargeDocuments => IconName::BookOpenText,
            Self::MultiLanguage => IconName::Globe,
            Self::AdvancedTables => IconName::Table,
            Self::Forms => IconName::SquareDashedText,
            Self::Math => IconName::Sigma,
            Self::SmartGraphics => IconName::QrCode,
            Self::Reviewing => IconName::FilePenLine,
            Self::SecurityPrivacy => IconName::ShieldCheck,
            Self::ShapesAndObjects => IconName::Shapes,
            Self::DesignAndBackground => IconName::Palette,
            Self::DesktopPublishing => IconName::Columns3,
            Self::StylesAndTemplates => IconName::LayoutTemplate,
            Self::MultiFormatExport => IconName::FileText,
        }
    }

    /// Onboarding wizard step number (`2` = Document Workflows, `3` = Content & Specialized Tools).
    #[must_use]
    pub const fn wizard_step(self) -> u8 {
        match self {
            Self::Scientific
            | Self::LargeDocuments
            | Self::Reviewing
            | Self::MultiLanguage
            | Self::SecurityPrivacy
            | Self::StylesAndTemplates
            | Self::MultiFormatExport => 2,
            Self::AdvancedTables
            | Self::Forms
            | Self::Math
            | Self::SmartGraphics
            | Self::ShapesAndObjects
            | Self::DesignAndBackground
            | Self::DesktopPublishing => 3,
        }
    }
}

/// Onboarding profile preset pre-filling feature visibility toggles.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OnboardingPreset {
    Minimal = 0,
    Business = 1,
    Academic = 2,
    Full = 3,
}

impl OnboardingPreset {
    /// All presets in display order.
    pub const ALL: [Self; 4] = [Self::Minimal, Self::Business, Self::Academic, Self::Full];

    /// Localization key for the preset title.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Minimal => "onboarding.presetMinimal",
            Self::Business => "onboarding.presetBusiness",
            Self::Academic => "onboarding.presetAcademic",
            Self::Full => "onboarding.presetFull",
        }
    }

    /// Localization key for the preset summary description.
    #[must_use]
    pub const fn description_key(self) -> &'static str {
        match self {
            Self::Minimal => "onboarding.presetMinimalDesc",
            Self::Business => "onboarding.presetBusinessDesc",
            Self::Academic => "onboarding.presetAcademicDesc",
            Self::Full => "onboarding.presetFullDesc",
        }
    }

    /// Bundled icon representing this preset.
    #[must_use]
    pub const fn icon(self) -> IconName {
        match self {
            Self::Minimal => IconName::FileText,
            Self::Business => IconName::FilePenLine,
            Self::Academic => IconName::BookOpen,
            Self::Full => IconName::SlidersHorizontal,
        }
    }
}

/// Persisted per-group visibility preferences and onboarding completion flag.
///
/// Missing fields in older `settings.json` files default to `true` (`onboarding_completed = true`
/// and every feature group visible) so existing users keep their current workspace untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FeatureVisibility {
    #[serde(default = "default_true")]
    pub onboarding_completed: bool,
    #[serde(default = "default_true")]
    pub scientific: bool,
    #[serde(default = "default_true")]
    pub large_documents: bool,
    #[serde(default = "default_true")]
    pub multi_language: bool,
    #[serde(default = "default_true")]
    pub advanced_tables: bool,
    #[serde(default = "default_true")]
    pub forms: bool,
    #[serde(default = "default_true")]
    pub math: bool,
    #[serde(default = "default_true")]
    pub smart_graphics: bool,
    #[serde(default = "default_true")]
    pub reviewing: bool,
    #[serde(default = "default_true")]
    pub security_privacy: bool,
    #[serde(default = "default_true")]
    pub shapes_and_objects: bool,
    #[serde(default = "default_true")]
    pub design_and_background: bool,
    #[serde(default = "default_true")]
    pub desktop_publishing: bool,
    #[serde(default = "default_true")]
    pub styles_and_templates: bool,
    #[serde(default = "default_true")]
    pub multi_format_export: bool,
}

impl Default for FeatureVisibility {
    fn default() -> Self {
        Self::all_enabled()
    }
}

impl FeatureVisibility {
    /// Returns settings with onboarding marked complete and all 14 feature groups enabled.
    #[must_use]
    pub const fn all_enabled() -> Self {
        Self {
            onboarding_completed: true,
            scientific: true,
            large_documents: true,
            multi_language: true,
            advanced_tables: true,
            forms: true,
            math: true,
            smart_graphics: true,
            reviewing: true,
            security_privacy: true,
            shapes_and_objects: true,
            design_and_background: true,
            desktop_publishing: true,
            styles_and_templates: true,
            multi_format_export: true,
        }
    }

    /// Returns initial defaults for a brand-new profile (`onboarding_completed = false`).
    #[must_use]
    pub const fn new_first_run() -> Self {
        Self {
            onboarding_completed: false,
            ..Self::all_enabled()
        }
    }

    /// Returns settings with all 14 optional groups disabled (core writing features only).
    #[must_use]
    pub const fn minimal() -> Self {
        Self {
            onboarding_completed: true,
            scientific: false,
            large_documents: false,
            multi_language: false,
            advanced_tables: false,
            forms: false,
            math: false,
            smart_graphics: false,
            reviewing: false,
            security_privacy: false,
            shapes_and_objects: false,
            design_and_background: false,
            desktop_publishing: false,
            styles_and_templates: false,
            multi_format_export: false,
        }
    }

    /// Builds visibility flags matching `preset` with `onboarding_completed = true`.
    #[must_use]
    pub const fn from_preset(preset: OnboardingPreset) -> Self {
        match preset {
            OnboardingPreset::Minimal => Self::minimal(),
            OnboardingPreset::Business => Self {
                advanced_tables: true,
                forms: true,
                reviewing: true,
                security_privacy: true,
                shapes_and_objects: true,
                design_and_background: true,
                ..Self::minimal()
            },
            OnboardingPreset::Academic => Self {
                scientific: true,
                large_documents: true,
                multi_language: true,
                advanced_tables: true,
                math: true,
                reviewing: true,
                styles_and_templates: true,
                ..Self::minimal()
            },
            OnboardingPreset::Full => Self::all_enabled(),
        }
    }

    /// Returns `true` when `group` is enabled.
    #[must_use]
    pub const fn is_enabled(&self, group: FeatureGroup) -> bool {
        match group {
            FeatureGroup::Scientific => self.scientific,
            FeatureGroup::LargeDocuments => self.large_documents,
            FeatureGroup::MultiLanguage => self.multi_language,
            FeatureGroup::AdvancedTables => self.advanced_tables,
            FeatureGroup::Forms => self.forms,
            FeatureGroup::Math => self.math,
            FeatureGroup::SmartGraphics => self.smart_graphics,
            FeatureGroup::Reviewing => self.reviewing,
            FeatureGroup::SecurityPrivacy => self.security_privacy,
            FeatureGroup::ShapesAndObjects => self.shapes_and_objects,
            FeatureGroup::DesignAndBackground => self.design_and_background,
            FeatureGroup::DesktopPublishing => self.desktop_publishing,
            FeatureGroup::StylesAndTemplates => self.styles_and_templates,
            FeatureGroup::MultiFormatExport => self.multi_format_export,
        }
    }

    /// Enables or disables `group`.
    pub fn set_enabled(&mut self, group: FeatureGroup, enabled: bool) {
        let slot = match group {
            FeatureGroup::Scientific => &mut self.scientific,
            FeatureGroup::LargeDocuments => &mut self.large_documents,
            FeatureGroup::MultiLanguage => &mut self.multi_language,
            FeatureGroup::AdvancedTables => &mut self.advanced_tables,
            FeatureGroup::Forms => &mut self.forms,
            FeatureGroup::Math => &mut self.math,
            FeatureGroup::SmartGraphics => &mut self.smart_graphics,
            FeatureGroup::Reviewing => &mut self.reviewing,
            FeatureGroup::SecurityPrivacy => &mut self.security_privacy,
            FeatureGroup::ShapesAndObjects => &mut self.shapes_and_objects,
            FeatureGroup::DesignAndBackground => &mut self.design_and_background,
            FeatureGroup::DesktopPublishing => &mut self.desktop_publishing,
            FeatureGroup::StylesAndTemplates => &mut self.styles_and_templates,
            FeatureGroup::MultiFormatExport => &mut self.multi_format_export,
        };
        *slot = enabled;
    }

    /// Counts how many of the 14 optional groups are currently enabled.
    #[must_use]
    pub fn enabled_count(&self) -> usize {
        FeatureGroup::ALL
            .into_iter()
            .filter(|&group| self.is_enabled(group))
            .count()
    }

    /// Returns the matching [`OnboardingPreset`] if all 14 group flags match it exactly.
    #[must_use]
    pub fn matching_preset(&self) -> Option<OnboardingPreset> {
        OnboardingPreset::ALL.into_iter().find(|&preset| {
            let target = Self::from_preset(preset);
            FeatureGroup::ALL
                .into_iter()
                .all(|g| self.is_enabled(g) == target.is_enabled(g))
        })
    }

    /// Returns `true` when `slot_id` belongs to no optional group or its group is enabled.
    #[must_use]
    pub fn is_slot_visible(&self, slot_id: &str) -> bool {
        feature_group_for_slot(slot_id).is_none_or(|g| self.is_enabled(g))
    }

    /// Returns `true` when `panel` belongs to no optional group or its group is enabled.
    #[must_use]
    pub const fn is_panel_visible(&self, panel: ActivePanel) -> bool {
        match feature_group_for_panel(panel) {
            Some(g) => self.is_enabled(g),
            None => true,
        }
    }

    /// Returns `true` when `dialog` belongs to no optional group or its group is enabled.
    #[must_use]
    pub const fn is_dialog_visible(&self, dialog: ActiveDialog) -> bool {
        match feature_group_for_dialog(dialog) {
            Some(g) => self.is_enabled(g),
            None => true,
        }
    }

    /// Returns `true` when engine `command_id` belongs to no optional group or its group is enabled.
    #[must_use]
    pub fn is_command_visible(&self, command_id: &str) -> bool {
        feature_group_for_command(command_id).is_none_or(|g| self.is_enabled(g))
    }

    /// Returns `true` when navigator category `kind` is visible.
    #[must_use]
    pub const fn is_navigator_kind_visible(&self, kind: NavigatorObjectKind) -> bool {
        match feature_group_for_navigator_kind(kind) {
            Some(g) => self.is_enabled(g),
            None => true,
        }
    }

    /// Returns `true` when Go To target `target` is visible.
    #[must_use]
    pub const fn is_goto_target_visible(&self, target: GoToTargetKind) -> bool {
        match feature_group_for_goto_target(target) {
            Some(g) => self.is_enabled(g),
            None => true,
        }
    }

    /// Returns `true` when Insert Symbol category `category` is visible.
    #[must_use]
    pub const fn is_symbol_category_visible(&self, category: SymbolCategory) -> bool {
        match feature_group_for_symbol_category(category) {
            Some(g) => self.is_enabled(g),
            None => true,
        }
    }

    /// Returns `true` when Classic toolbar `toolbar_id` is visible.
    #[must_use]
    pub fn is_classic_toolbar_visible(&self, toolbar_id: &str) -> bool {
        feature_group_for_classic_toolbar(toolbar_id).is_none_or(|g| self.is_enabled(g))
    }
}

/// Maps a chrome [`SlotId`](rocx_contracts::SlotId) string to its optional [`FeatureGroup`], if any.
#[must_use]
pub fn feature_group_for_slot(slot_id: &str) -> Option<FeatureGroup> {
    match slot_id {
        // 1. Scientific document features
        "bibliography.insertCitation"
        | "bibliography.manageSources"
        | "bibliography.style"
        | "bibliography.insertBibliography"
        | "insert.footnote"
        | "insert.endnote"
        | "insert.caption"
        | "insert.tableOfFigures"
        | "insert.crossReference"
        | "fields.updateAll"
        | "tools.compliance" => Some(FeatureGroup::Scientific),

        // 2. Large volume documents
        "master.manage"
        | "master.convertToMaster"
        | "master.applyTemplateToAll"
        | "view.bookView"
        | "paragraph.chapterNumbering"
        | "insert.sectionBreakEvenPage"
        | "insert.sectionBreakOddPage"
        | "headerFooter.differentOddEven"
        | "headerFooter.prevSection"
        | "headerFooter.nextSection"
        | "headerFooter.linkToPrevious"
        | "insert.toc"
        | "insert.markIndexEntry"
        | "insert.markTcEntry"
        | "insert.index"
        | "index.applyConcordance"
        | "view.outlineView"
        | "outline.promote"
        | "outline.demote"
        | "outline.demoteToBody"
        | "outline.moveUp"
        | "outline.moveDown" => Some(FeatureGroup::LargeDocuments),

        // 3. Multi-language features
        "tools.language"
        | "tools.languagesOverview"
        | "tools.dictionaries"
        | "view.languageTags"
        | "view.direction"
        | "view.setLocale" => {
            Some(FeatureGroup::MultiLanguage)
        }

        // 4. Advanced table features
        "table.editTableStyle"
        | "table.formula"
        | "table.sort"
        | "table.convertTextToTable"
        | "table.convertTableToText" => Some(FeatureGroup::AdvancedTables),

        // 5. Forms
        "insert.contentControl"
        | "form.properties"
        | "form.designMode"
        | "form.prevField"
        | "form.nextField"
        | "form.validateAll"
        | "form.removeControl" => Some(FeatureGroup::Forms),

        // 6. Mathematical expressions
        "insert.equation"
        | "equation.edit"
        | "equation.fraction"
        | "equation.sqrt"
        | "equation.integral"
        | "equation.sum"
        | "equation.matrix"
        | "equation.brackets"
        | "equation.superscript"
        | "equation.subscript"
        | "equation.remove" => Some(FeatureGroup::Math),

        // 7. Smart Graphics, QR & barcodes
        "insert.smartArt" | "insert.barcode" => Some(FeatureGroup::SmartGraphics),

        // 8. Reviewing documents
        "review.track_changes"
        | "review.markup_mode"
        | "review.show_markup"
        | "review.reviewing_pane"
        | "review.accept"
        | "review.accept_next"
        | "review.accept_all"
        | "review.reject"
        | "review.reject_next"
        | "review.reject_all"
        | "review.prev_change"
        | "review.next_change"
        | "comment.new"
        | "comment.delete"
        | "comment.prev"
        | "comment.next"
        | "comment.show_pane"
        | "version.history"
        | "version.save_named"
        | "compare.documents"
        | "review.merge" => Some(FeatureGroup::Reviewing),

        // 9. Document security, privacy & redaction
        "review.protectDocument" | "review.inspectPrivacy" | "review.redact" => {
            Some(FeatureGroup::SecurityPrivacy)
        }

        // 10. Vector shapes, text boxes & embedded objects
        "insert.shape"
        | "insert.textBox"
        | "shape.properties"
        | "shape.fillColor"
        | "shape.outlineColor"
        | "shape.outlineDash"
        | "shape.editText"
        | "shape.linkTextBox"
        | "shape.unlinkTextBox"
        | "shape.wrap"
        | "shape.rotateClockwise"
        | "shape.flipHorizontal"
        | "shape.flipVertical"
        | "shape.resize"
        | "shape.delete"
        | "insert.oleObject"
        | "insert.media" => Some(FeatureGroup::ShapesAndObjects),

        // 11. Document design, themes & page backgrounds
        "design.themes" | "design.colors" | "design.fonts" | "insert.watermark"
        | "design.pageColor" | "design.pageBorders" => Some(FeatureGroup::DesignAndBackground),

        // 12. Desktop publishing & advanced layout
        "layout.columns"
        | "layout.lineNumbers"
        | "layout.hyphenation"
        | "layout.paragraphComposer"
        | "insert.dropCap"
        | "view.gridlines"
        | "view.snapToGrid"
        | "view.baselineGrid"
        | "view.boundaries"
        | "view.gridConfig"
        | "view.splitView"
        | "view.splitSideBySide"
        | "tools.fontViewer" => Some(FeatureGroup::DesktopPublishing),

        // 13. Advanced styles & template authoring
        "styles.new"
        | "styles.modify"
        | "style.updateFromSelection"
        | "styles.manage"
        | "styles.inspector"
        | "view.styleSpotlight"
        | "file.newFromTemplate"
        | "file.updateAttachedTemplate" => Some(FeatureGroup::StylesAndTemplates),

        // 14. Multi-format & batch export (PDF stays core)
        "file.exportMarkdown"
        | "file.exportOdt"
        | "file.exportFodt"
        | "file.exportHwpx"
        | "file.exportRtf"
        | "file.exportTxt"
        | "file.exportHtml"
        | "file.exportEpub"
        | "file.exportMulti" => Some(FeatureGroup::MultiFormatExport),

        _ => None,
    }
}

/// Maps a side panel [`ActivePanel`] to its owning [`FeatureGroup`], if optional.
#[must_use]
pub const fn feature_group_for_panel(panel: ActivePanel) -> Option<FeatureGroup> {
    match panel {
        ActivePanel::Comments | ActivePanel::Reviewing | ActivePanel::VersionHistory => {
            Some(FeatureGroup::Reviewing)
        }
        ActivePanel::Styles | ActivePanel::StyleInspector => Some(FeatureGroup::StylesAndTemplates),
        ActivePanel::None
        | ActivePanel::Navigation
        | ActivePanel::ImageSettings
        | ActivePanel::TableSettings => None,
    }
}

/// Maps a modal dialog [`ActiveDialog`] to its owning [`FeatureGroup`], if optional.
#[must_use]
pub const fn feature_group_for_dialog(dialog: ActiveDialog) -> Option<FeatureGroup> {
    match dialog {
        ActiveDialog::Caption
        | ActiveDialog::TableOfFigures
        | ActiveDialog::CrossReference
        | ActiveDialog::ManageSources
        | ActiveDialog::InsertCitation
        | ActiveDialog::Compliance
        | ActiveDialog::ComplianceCorrect => Some(FeatureGroup::Scientific),

        ActiveDialog::MasterDocument
        | ActiveDialog::ConvertToMasterPrompt
        | ActiveDialog::ConvertToMasterDocument
        | ActiveDialog::MultiOpenPrompt
        | ActiveDialog::MasterApplyTemplate
        | ActiveDialog::MarkIndexEntry
        | ActiveDialog::MarkTocEntry
        | ActiveDialog::InsertIndex => Some(FeatureGroup::LargeDocuments),

        ActiveDialog::Language | ActiveDialog::LanguagesOverview => {
            Some(FeatureGroup::MultiLanguage)
        }

        ActiveDialog::TableStyle
        | ActiveDialog::TableFormula
        | ActiveDialog::TableSort
        | ActiveDialog::ConvertTextTable { .. } => Some(FeatureGroup::AdvancedTables),

        ActiveDialog::ContentControl => Some(FeatureGroup::Forms),

        ActiveDialog::Equation => Some(FeatureGroup::Math),

        ActiveDialog::SmartArt | ActiveDialog::InsertBarcode => Some(FeatureGroup::SmartGraphics),

        ActiveDialog::CompareDocuments
        | ActiveDialog::MergeDocuments
        | ActiveDialog::SaveNamedVersion => Some(FeatureGroup::Reviewing),

        ActiveDialog::ProtectDocument
        | ActiveDialog::PrivacyInspector
        | ActiveDialog::Redaction => Some(FeatureGroup::SecurityPrivacy),

        ActiveDialog::InsertShape
        | ActiveDialog::ShapeProperties
        | ActiveDialog::ShapeResize
        | ActiveDialog::InsertMediaOle => Some(FeatureGroup::ShapesAndObjects),

        ActiveDialog::Watermark | ActiveDialog::PageBorders => {
            Some(FeatureGroup::DesignAndBackground)
        }

        ActiveDialog::DropCap
        | ActiveDialog::LineNumbers
        | ActiveDialog::Hyphenation
        | ActiveDialog::FontViewer => Some(FeatureGroup::DesktopPublishing),

        ActiveDialog::NewStyle | ActiveDialog::ModifyStyle | ActiveDialog::ManageStyles => {
            Some(FeatureGroup::StylesAndTemplates)
        }

        ActiveDialog::BatchExport => Some(FeatureGroup::MultiFormatExport),

        ActiveDialog::None
        | ActiveDialog::Font
        | ActiveDialog::Paragraph
        | ActiveDialog::Tabs
        | ActiveDialog::BordersAndShading
        | ActiveDialog::PageSetup
        | ActiveDialog::TableProperties
        | ActiveDialog::SplitCell
        | ActiveDialog::ImageProperties
        | ActiveDialog::ImageCrop
        | ActiveDialog::ImageResize
        | ActiveDialog::Hyperlink
        | ActiveDialog::Bookmark
        | ActiveDialog::FindReplace { .. }
        | ActiveDialog::WordCount
        | ActiveDialog::Spelling
        | ActiveDialog::Thesaurus
        | ActiveDialog::Print
        | ActiveDialog::About
        | ActiveDialog::RecoveryPrompt
        | ActiveDialog::UnsavedChangesPrompt
        | ActiveDialog::MarkdownSaveLossPrompt
        | ActiveDialog::OdtSaveLossPrompt
        | ActiveDialog::PasteSpecial
        | ActiveDialog::Settings
        | ActiveDialog::OnboardingWizard
        | ActiveDialog::InsertSymbol
        | ActiveDialog::GoTo
        | ActiveDialog::DocumentProperties
        | ActiveDialog::InsertTable
        | ActiveDialog::MultilevelList
        | ActiveDialog::CompressImage
        | ActiveDialog::ExportLossPrompt
        | ActiveDialog::ColorPicker
        | ActiveDialog::ImportNotices
        | ActiveDialog::UpdateCheck
        | ActiveDialog::MailMerge
        | ActiveDialog::EditionAction => None,
    }
}

/// Maps a canonical engine command identifier (used by shortcuts and direct dispatch) to its [`FeatureGroup`].
#[must_use]
pub fn feature_group_for_command(command_id: &str) -> Option<FeatureGroup> {
    if let Some(group) = feature_group_for_slot(command_id) {
        return Some(group);
    }
    match command_id {
        // Scientific
        "bibliography.setStyle" | "proof.checkCompliance" | "proof.ignoreComplianceOccurrence" => {
            Some(FeatureGroup::Scientific)
        }

        // Large volume documents
        "view.outlineView"
        | "view.bookView"
        | "list.chapterNumbering"
        | "master.insertSubdoc"
        | "master.unlinkSubdoc"
        | "master.reorderSubdoc" => Some(FeatureGroup::LargeDocuments),

        // Multi-language
        "proof.setLanguage" | "view.set_locale" | "view.toggleLanguageTags" => {
            Some(FeatureGroup::MultiLanguage)
        }

        // Advanced tables
        "table.applyStyle" => Some(FeatureGroup::AdvancedTables),

        // Forms
        "form.insertControl" | "form.updateControl" | "form.toggleDesignMode" => {
            Some(FeatureGroup::Forms)
        }

        // Math
        "equation.insertFraction"
        | "equation.insertSqrt"
        | "equation.insertIntegral"
        | "equation.insertSum"
        | "equation.insertMatrix"
        | "equation.insertBrackets"
        | "equation.insertSuperscript"
        | "equation.insertSubscript"
        | "equation.updateOmml" => Some(FeatureGroup::Math),

        // Reviewing
        "review.toggleTrackChanges"
        | "review.setMarkupMode"
        | "review.setMarkupFilter"
        | "review.acceptChange"
        | "review.acceptAndNext"
        | "review.acceptAll"
        | "review.rejectChange"
        | "review.rejectAndNext"
        | "review.rejectAll"
        | "review.nextChange"
        | "review.prevChange"
        | "comment.create"
        | "comment.reply"
        | "comment.resolve"
        | "comment.edit"
        | "comment.nextComment"
        | "comment.prevComment"
        | "compare.compareDocuments"
        | "compare.merge3Way"
        | "version.saveNamed"
        | "version.restoreCopy"
        | "version.restoreIntoCurrent" => Some(FeatureGroup::Reviewing),

        // Security, privacy & redaction
        "doc.protect" | "privacy.inspect" | "redact.apply" => Some(FeatureGroup::SecurityPrivacy),

        // Shapes & embedded objects
        "media.remove" | "media.insert" | "ole.insert" => Some(FeatureGroup::ShapesAndObjects),

        // Design & backgrounds
        "design.applyTheme"
        | "design.applyColors"
        | "design.applyFonts"
        | "design.setPageColor"
        | "design.setPageBorders" => Some(FeatureGroup::DesignAndBackground),

        // Desktop publishing & advanced layout
        "doc.setParagraphComposer"
        | "view.toggleGridlines"
        | "view.toggleSnapToGrid"
        | "view.toggleBaselineGrid"
        | "view.toggleBoundaries"
        | "view.setGridConfig"
        | "view.toggleSplitView"
        | "view.toggleSplitSideBySide" => Some(FeatureGroup::DesktopPublishing),

        // Styles & templates
        "style.create"
        | "style.modify"
        | "style.delete"
        | "style.importFromTemplate"
        | "view.toggleStyleSpotlight" => Some(FeatureGroup::StylesAndTemplates),

        _ => None,
    }
}

/// Maps an Object Navigator category to its owning [`FeatureGroup`], if optional.
#[must_use]
pub const fn feature_group_for_navigator_kind(kind: NavigatorObjectKind) -> Option<FeatureGroup> {
    match kind {
        NavigatorObjectKind::Captions
        | NavigatorObjectKind::Footnotes
        | NavigatorObjectKind::Endnotes
        | NavigatorObjectKind::Citations
        | NavigatorObjectKind::Fields => Some(FeatureGroup::Scientific),

        NavigatorObjectKind::IndexEntries | NavigatorObjectKind::Subdocuments => {
            Some(FeatureGroup::LargeDocuments)
        }

        NavigatorObjectKind::FormControls => Some(FeatureGroup::Forms),

        NavigatorObjectKind::Equations => Some(FeatureGroup::Math),

        NavigatorObjectKind::SmartArt => Some(FeatureGroup::SmartGraphics),

        NavigatorObjectKind::Comments => Some(FeatureGroup::Reviewing),

        NavigatorObjectKind::ShapesAndTextBoxes | NavigatorObjectKind::MediaOle => {
            Some(FeatureGroup::ShapesAndObjects)
        }

        NavigatorObjectKind::Tables
        | NavigatorObjectKind::Images
        | NavigatorObjectKind::Bookmarks
        | NavigatorObjectKind::Sections
        | NavigatorObjectKind::Hyperlinks => None,
    }
}

/// Maps a `Go To` dialog target kind to its owning [`FeatureGroup`], if optional.
#[must_use]
pub const fn feature_group_for_goto_target(target: GoToTargetKind) -> Option<FeatureGroup> {
    match target {
        GoToTargetKind::Footnote | GoToTargetKind::Endnote => Some(FeatureGroup::Scientific),
        GoToTargetKind::Comment => Some(FeatureGroup::Reviewing),
        GoToTargetKind::Page
        | GoToTargetKind::Section
        | GoToTargetKind::Line
        | GoToTargetKind::Bookmark
        | GoToTargetKind::Heading
        | GoToTargetKind::Table
        | GoToTargetKind::Graphic => None,
    }
}

/// Maps an `Insert Symbol` palette category to its owning [`FeatureGroup`], if optional.
#[must_use]
pub const fn feature_group_for_symbol_category(category: SymbolCategory) -> Option<FeatureGroup> {
    match category {
        SymbolCategory::Math => Some(FeatureGroup::Math),
        SymbolCategory::Common
        | SymbolCategory::Currency
        | SymbolCategory::Greek
        | SymbolCategory::Arrows
        | SymbolCategory::BoxShapes
        | SymbolCategory::Punctuation
        | SymbolCategory::LatinExt => None,
    }
}

/// Maps a Classic toolbar identifier to its owning [`FeatureGroup`], if optional.
#[must_use]
pub fn feature_group_for_classic_toolbar(toolbar_id: &str) -> Option<FeatureGroup> {
    match toolbar_id {
        "reviewing" => Some(FeatureGroup::Reviewing),
        "equation" => Some(FeatureGroup::Math),
        "shape" => Some(FeatureGroup::ShapesAndObjects),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use rocx_commands::{SLOT_REGISTRY, slot_descriptor};

    use super::{
        FeatureGroup, FeatureVisibility, OnboardingPreset, feature_group_for_classic_toolbar,
        feature_group_for_command, feature_group_for_dialog, feature_group_for_goto_target,
        feature_group_for_navigator_kind, feature_group_for_panel, feature_group_for_slot,
        feature_group_for_symbol_category,
    };
    use crate::state::{ActiveDialog, ActivePanel};
    use crate::ui::dialogs::shell_dialogs::{GoToTargetKind, SymbolCategory};
    use crate::ui::object_navigator::NavigatorObjectKind;

    #[test]
    fn serde_defaults_existing_profiles_as_onboarded_and_all_enabled() {
        let legacy: FeatureVisibility = serde_json::from_str("{}").expect("empty object parses");
        assert!(legacy.onboarding_completed);
        assert_eq!(legacy.enabled_count(), FeatureGroup::ALL.len());
        assert_eq!(legacy.matching_preset(), Some(OnboardingPreset::Full));

        let partial: FeatureVisibility =
            serde_json::from_str(r#"{"onboardingCompleted":false,"math":false}"#)
                .expect("partial object parses");
        assert!(!partial.onboarding_completed);
        assert!(!partial.is_enabled(FeatureGroup::Math));
        assert!(partial.is_enabled(FeatureGroup::Scientific));
        assert_eq!(partial.enabled_count(), 13);

        let first_run = FeatureVisibility::new_first_run();
        assert!(!first_run.onboarding_completed);
        assert_eq!(first_run.enabled_count(), 14);
    }

    #[test]
    fn presets_and_set_enabled_cover_all_groups() {
        let minimal = FeatureVisibility::from_preset(OnboardingPreset::Minimal);
        assert!(minimal.onboarding_completed);
        assert_eq!(minimal.enabled_count(), 0);
        assert_eq!(minimal.matching_preset(), Some(OnboardingPreset::Minimal));

        let business = FeatureVisibility::from_preset(OnboardingPreset::Business);
        assert_eq!(business.matching_preset(), Some(OnboardingPreset::Business));
        assert!(business.is_enabled(FeatureGroup::Reviewing));
        assert!(business.is_enabled(FeatureGroup::SecurityPrivacy));
        assert!(!business.is_enabled(FeatureGroup::Math));

        let academic = FeatureVisibility::from_preset(OnboardingPreset::Academic);
        assert_eq!(academic.matching_preset(), Some(OnboardingPreset::Academic));
        assert!(academic.is_enabled(FeatureGroup::Scientific));
        assert!(academic.is_enabled(FeatureGroup::LargeDocuments));
        assert!(academic.is_enabled(FeatureGroup::Math));
        assert!(!academic.is_enabled(FeatureGroup::Forms));

        let mut custom = academic;
        custom.set_enabled(FeatureGroup::Forms, true);
        assert_eq!(custom.matching_preset(), None);

        for group in FeatureGroup::ALL {
            assert!(!group.label_key().is_empty());
            assert!(!group.description_key().is_empty());
            assert!(!group.question_key().is_empty());
            assert!(matches!(group.wizard_step(), 2 | 3));
            let _ = group.icon();
            let mut single = FeatureVisibility::minimal();
            single.set_enabled(group, true);
            assert!(single.is_enabled(group));
            assert_eq!(single.enabled_count(), 1);
        }

        for preset in OnboardingPreset::ALL {
            assert!(!preset.label_key().is_empty());
            assert!(!preset.description_key().is_empty());
            let _ = preset.icon();
        }
    }

    #[test]
    fn all_mapped_slots_exist_in_slot_registry_and_roundtrip_visibility() {
        let known_slots: &[&str] = &[
            "bibliography.insertCitation",
            "bibliography.manageSources",
            "bibliography.style",
            "bibliography.insertBibliography",
            "insert.footnote",
            "insert.endnote",
            "insert.caption",
            "insert.tableOfFigures",
            "insert.crossReference",
            "fields.updateAll",
            "tools.compliance",
            "master.manage",
            "master.convertToMaster",
            "view.bookView",
            "paragraph.chapterNumbering",
            "insert.sectionBreakEvenPage",
            "insert.sectionBreakOddPage",
            "headerFooter.differentOddEven",
            "headerFooter.prevSection",
            "headerFooter.nextSection",
            "headerFooter.linkToPrevious",
            "insert.toc",
            "insert.markIndexEntry",
            "insert.markTcEntry",
            "insert.index",
            "index.applyConcordance",
            "view.outlineView",
            "outline.promote",
            "outline.demote",
            "outline.demoteToBody",
            "outline.moveUp",
            "outline.moveDown",
            "tools.language",
            "tools.dictionaries",
            "view.direction",
            "view.setLocale",
            "table.editTableStyle",
            "table.formula",
            "table.sort",
            "table.convertTextToTable",
            "table.convertTableToText",
            "insert.contentControl",
            "form.properties",
            "form.designMode",
            "form.prevField",
            "form.nextField",
            "form.validateAll",
            "form.removeControl",
            "insert.equation",
            "equation.edit",
            "equation.fraction",
            "equation.sqrt",
            "equation.integral",
            "equation.sum",
            "equation.matrix",
            "equation.brackets",
            "equation.superscript",
            "equation.subscript",
            "equation.remove",
            "insert.smartArt",
            "insert.barcode",
            "review.track_changes",
            "review.markup_mode",
            "review.show_markup",
            "review.reviewing_pane",
            "review.accept",
            "review.accept_next",
            "review.accept_all",
            "review.reject",
            "review.reject_next",
            "review.reject_all",
            "review.prev_change",
            "review.next_change",
            "comment.new",
            "comment.delete",
            "comment.prev",
            "comment.next",
            "comment.show_pane",
            "version.history",
            "version.save_named",
            "compare.documents",
            "review.merge",
            "review.protectDocument",
            "review.inspectPrivacy",
            "review.redact",
            "insert.shape",
            "insert.textBox",
            "shape.properties",
            "shape.fillColor",
            "shape.outlineColor",
            "shape.outlineDash",
            "shape.editText",
            "shape.linkTextBox",
            "shape.unlinkTextBox",
            "shape.wrap",
            "shape.rotateClockwise",
            "shape.flipHorizontal",
            "shape.flipVertical",
            "shape.resize",
            "shape.delete",
            "insert.oleObject",
            "insert.media",
            "design.themes",
            "design.colors",
            "design.fonts",
            "insert.watermark",
            "design.pageColor",
            "design.pageBorders",
            "layout.columns",
            "layout.lineNumbers",
            "layout.hyphenation",
            "layout.paragraphComposer",
            "insert.dropCap",
            "view.gridlines",
            "view.snapToGrid",
            "view.baselineGrid",
            "view.boundaries",
            "view.gridConfig",
            "view.splitView",
            "view.splitSideBySide",
            "tools.fontViewer",
            "styles.new",
            "styles.modify",
            "style.updateFromSelection",
            "styles.manage",
            "styles.inspector",
            "view.styleSpotlight",
            "file.newFromTemplate",
            "file.updateAttachedTemplate",
            "file.exportMarkdown",
            "file.exportOdt",
            "file.exportFodt",
            "file.exportHwpx",
            "file.exportRtf",
            "file.exportTxt",
            "file.exportHtml",
            "file.exportEpub",
            "file.exportMulti",
        ];

        let minimal = FeatureVisibility::minimal();
        for &slot_id in known_slots {
            assert!(
                slot_descriptor(slot_id).is_some(),
                "mapped slot `{slot_id}` missing from SLOT_REGISTRY"
            );
            assert!(
                feature_group_for_slot(slot_id).is_some(),
                "slot `{slot_id}` should map to a FeatureGroup"
            );
            assert!(!minimal.is_slot_visible(slot_id));
        }

        // Core slots remain visible even under minimal preset.
        for core in [
            "file.new",
            "file.open",
            "file.save",
            "file.exportPdf",
            "file.print",
            "text.bold",
            "insert.table",
            "insert.image",
            "app.settings",
        ] {
            assert!(
                SLOT_REGISTRY.iter().any(|s| s.id == core),
                "core slot `{core}` missing"
            );
            assert!(minimal.is_slot_visible(core));
        }
    }

    #[test]
    fn panel_and_dialog_mappings_work() {
        let minimal = FeatureVisibility::minimal();
        assert!(!minimal.is_panel_visible(ActivePanel::Comments));
        assert!(!minimal.is_panel_visible(ActivePanel::Styles));
        assert!(minimal.is_panel_visible(ActivePanel::Navigation));
        assert!(minimal.is_panel_visible(ActivePanel::TableSettings));
        assert_eq!(
            feature_group_for_panel(ActivePanel::VersionHistory),
            Some(FeatureGroup::Reviewing)
        );

        assert!(!minimal.is_dialog_visible(ActiveDialog::Equation));
        assert!(!minimal.is_dialog_visible(ActiveDialog::Compliance));
        assert!(minimal.is_dialog_visible(ActiveDialog::Settings));
        assert!(minimal.is_dialog_visible(ActiveDialog::OnboardingWizard));
        assert_eq!(
            feature_group_for_dialog(ActiveDialog::Redaction),
            Some(FeatureGroup::SecurityPrivacy)
        );
        assert!(!minimal.is_dialog_visible(ActiveDialog::ConvertToMasterPrompt));
        assert!(!minimal.is_dialog_visible(ActiveDialog::ConvertToMasterDocument));
        assert!(!minimal.is_dialog_visible(ActiveDialog::MultiOpenPrompt));
        assert!(!minimal.is_dialog_visible(ActiveDialog::MasterApplyTemplate));
        assert_eq!(
            feature_group_for_dialog(ActiveDialog::ConvertToMasterPrompt),
            Some(FeatureGroup::LargeDocuments)
        );
        assert_eq!(
            feature_group_for_dialog(ActiveDialog::ConvertToMasterDocument),
            Some(FeatureGroup::LargeDocuments)
        );
        assert_eq!(
            feature_group_for_dialog(ActiveDialog::MultiOpenPrompt),
            Some(FeatureGroup::LargeDocuments)
        );
        assert_eq!(
            feature_group_for_dialog(ActiveDialog::MasterApplyTemplate),
            Some(FeatureGroup::LargeDocuments)
        );
    }

    #[test]
    fn command_navigator_and_toolbar_mappings_work() {
        let minimal = FeatureVisibility::minimal();
        assert!(!minimal.is_command_visible("review.toggleTrackChanges"));
        assert!(!minimal.is_command_visible("insert.equation"));
        assert!(minimal.is_command_visible("text.bold"));
        assert_eq!(
            feature_group_for_command("comment.create"),
            Some(FeatureGroup::Reviewing)
        );
        assert!(!minimal.is_command_visible("master.convertToMaster"));
        assert_eq!(
            feature_group_for_command("master.convertToMaster"),
            Some(FeatureGroup::LargeDocuments)
        );
        assert!(!minimal.is_command_visible("master.applyTemplateToAll"));
        assert_eq!(
            feature_group_for_slot("master.applyTemplateToAll"),
            Some(FeatureGroup::LargeDocuments)
        );
        assert_eq!(
            feature_group_for_command("master.applyTemplateToAll"),
            Some(FeatureGroup::LargeDocuments)
        );

        assert!(!minimal.is_navigator_kind_visible(NavigatorObjectKind::Citations));
        assert!(minimal.is_navigator_kind_visible(NavigatorObjectKind::Tables));
        assert_eq!(
            feature_group_for_navigator_kind(NavigatorObjectKind::SmartArt),
            Some(FeatureGroup::SmartGraphics)
        );

        assert!(!minimal.is_goto_target_visible(GoToTargetKind::Comment));
        assert!(minimal.is_goto_target_visible(GoToTargetKind::Page));
        assert_eq!(
            feature_group_for_goto_target(GoToTargetKind::Footnote),
            Some(FeatureGroup::Scientific)
        );

        assert!(!minimal.is_symbol_category_visible(SymbolCategory::Math));
        assert!(minimal.is_symbol_category_visible(SymbolCategory::Common));
        assert_eq!(
            feature_group_for_symbol_category(SymbolCategory::Math),
            Some(FeatureGroup::Math)
        );

        assert!(!minimal.is_classic_toolbar_visible("reviewing"));
        assert!(minimal.is_classic_toolbar_visible("standard"));
        assert_eq!(
            feature_group_for_classic_toolbar("equation"),
            Some(FeatureGroup::Math)
        );
    }
}
