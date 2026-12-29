use super::*;

/// Splits ribbon Style Gallery chips into top and bottom rows (up to 3 chips per row).
#[must_use]
pub(crate) fn partition_style_gallery_rows(
    chips: &[StyleQuickPick],
) -> (&[StyleQuickPick], &[StyleQuickPick]) {
    let capped = chips.len().min(MAX_RIBBON_STYLE_CHIPS);
    let slice = &chips[..capped];
    let split = slice.len().min(3);
    slice.split_at(split)
}

pub(crate) fn attach_hover_preview<E: StatefulInteractiveElement>(
    el: E,
    target: Option<LivePreviewTarget>,
    preview: Option<&LivePreviewDispatcher>,
) -> E {
    if let (Some(tgt), Some(cb)) = (target, preview) {
        let enter_tgt = tgt.clone();
        let cb_owned = Rc::clone(cb);
        el.on_hover(move |hovered, window, app| {
            let action = if *hovered {
                LivePreviewAction::HoverEnter(enter_tgt.clone())
            } else {
                LivePreviewAction::HoverLeave(tgt.clone())
            };
            cb_owned(action, window, app);
        })
    } else {
        el
    }
}

pub(crate) fn attach_menu_dismiss_clear_preview(
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
    preview: Option<&LivePreviewDispatcher>,
) {
    if let Some(cb) = preview.cloned() {
        let menu_entity = cx.entity();
        window
            .subscribe(&menu_entity, cx, move |_, _: &DismissEvent, window, app| {
                cb(LivePreviewAction::Clear, window, app);
            })
            .detach();
    }
}

pub(crate) fn clear_live_preview_now(
    preview: Option<&LivePreviewDispatcher>,
    window: &mut Window,
    app: &mut App,
) {
    if let Some(cb) = preview {
        cb(LivePreviewAction::Clear, window, app);
    }
}

/// Line-spacing presets in line multiples; mirrors `line_spacing_presets()`.
#[must_use]
pub(crate) fn line_spacing_multiples_slice() -> &'static [f64] {
    &[1.0, 1.15, 1.5, 2.0, 2.5, 3.0]
}

/// Steps `current` by `delta` entries inside an ascending `presets` slice, clamping at bounds.
#[must_use]
pub(crate) fn step_preset_f32(presets: &[f32], current: f32, delta: i32) -> f32 {
    let as_f64: Vec<f64> = presets.iter().map(|&v| f64::from(v)).collect();
    step_preset_f64(&as_f64, f64::from(current), delta) as f32
}

/// Steps `current` by `delta` entries inside an ascending `f64` `presets` slice, clamping at bounds.
#[must_use]
pub(crate) fn step_preset_f64(presets: &[f64], current: f64, delta: i32) -> f64 {
    if presets.is_empty() {
        return current;
    }
    let last = presets.len().saturating_sub(1);
    if delta == 0 || !current.is_finite() {
        return presets[0];
    }
    let eps = 1e-4;
    if let Some((idx, _)) = presets
        .iter()
        .enumerate()
        .find(|(_, v)| (**v - current).abs() <= eps)
    {
        let target = if delta > 0 {
            idx.saturating_add(delta.unsigned_abs() as usize).min(last)
        } else {
            idx.saturating_sub(delta.unsigned_abs() as usize)
        };
        return presets[target];
    }
    if delta > 0 {
        let base = presets
            .iter()
            .position(|&v| v > current + eps)
            .unwrap_or(last);
        let extra = delta.unsigned_abs().saturating_sub(1) as usize;
        presets[base.saturating_add(extra).min(last)]
    } else {
        let base = presets
            .iter()
            .rposition(|&v| v < current - eps)
            .unwrap_or(0);
        let extra = delta.unsigned_abs().saturating_sub(1) as usize;
        presets[base.saturating_sub(extra)]
    }
}

pub(super) fn wrap_dropdown_preset_scroll<F>(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    child: AnyElement,
    on_step: F,
) -> AnyElement
where
    F: Fn(i32, &mut Window, &mut App) + 'static,
{
    if !slot.state.enabled {
        return child;
    }
    let id = SharedString::from(format!("{}-scroll-{}", ctx.id_prefix, slot.descriptor.id));
    div()
        .id(id)
        .on_scroll(move |ev: &ScrollEvent, window, app| {
            let dir = crate::ui::dialogs::steppers_previews::scroll_direction_from_delta(ev.delta);
            if dir == 0 {
                return;
            }
            app.stop_propagation();
            window.prevent_default();
            let modifier =
                crate::ui::dialogs::steppers_previews::step_modifier_from_gpui(ev.modifiers);
            let step = dir
                * if modifier == crate::measurement::StepModifier::Coarse {
                    2
                } else {
                    1
                };
            on_step(step, window, app);
        })
        .child(child)
        .into_any_element()
}

/// Returns line-spacing multiple for toolbar scroll stepping from resolved `LineSpacing`.
#[must_use]
pub(crate) fn line_spacing_multiple_from_style(ls: rocx_layout::LineSpacing) -> f64 {
    if ls.rule == LineSpacingRule::Auto && ls.value.is_finite() && ls.value > 0.0 {
        (ls.value / 240.0).clamp(0.5, 5.0)
    } else {
        1.15
    }
}

/// Returns standard Word point sizes for the Font Size dropdown.
#[must_use]
pub const fn font_size_presets() -> &'static [f32] {
    FONT_SIZE_PRESETS
}

/// Returns line-spacing multiple presets paired with display labels.
#[must_use]
pub const fn line_spacing_presets() -> &'static [(f64, &'static str)] {
    &[
        (1.0, "1.0"),
        (1.15, "1.15"),
        (1.5, "1.5"),
        (2.0, "2.0"),
        (2.5, "2.5"),
        (3.0, "3.0"),
    ]
}

/// Returns zoom presets `(factor, label)` for `view.zoom`.
#[must_use]
pub const fn zoom_presets() -> &'static [(f64, &'static str)] {
    &[
        (0.5, "50%"),
        (0.75, "75%"),
        (1.0, "100%"),
        (1.25, "125%"),
        (1.5, "150%"),
        (2.0, "200%"),
    ]
}

/// Returns text color swatches for `text.color`.
#[must_use]
pub const fn text_color_swatches() -> &'static [ColorSwatch] {
    TEXT_COLOR_SWATCHES
}

/// Returns highlight color swatches for `text.highlight`.
#[must_use]
pub const fn highlight_color_swatches() -> &'static [ColorSwatch] {
    HIGHLIGHT_SWATCHES
}

/// Returns fill swatches for `paragraph.shading` and `table.cellFill`.
#[must_use]
pub const fn shading_color_swatches() -> &'static [ColorSwatch] {
    SHADING_SWATCHES
}

/// Returns paper color swatches for `design.pageColor`.
#[must_use]
pub const fn page_color_swatches() -> &'static [ColorSwatch] {
    PAGE_COLOR_SWATCHES
}

/// Returns localized display name for any supported UI locale.
#[must_use]
pub const fn locale_display_name(locale: Locale) -> &'static str {
    locale.native_name()
}

/// Extracts declared font names from `word/fontTable.xml` in `pkg` (if present).
#[must_use]
pub fn collect_package_font_names(pkg: &OoxmlPackage) -> Vec<String> {
    let Ok(font_part_id) = PartId::new("word/fontTable.xml") else {
        return Vec::new();
    };
    let Some(part) = pkg.part(&font_part_id) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for node in &part.root.children {
        if let OoxmlNode::Element(el) = node
            && el.is_wml("font")
            && let Some(name) = el.wml_attr("name")
        {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                names.push(trimmed.to_owned());
            }
        }
    }
    names
}

/// Builds a case-insensitively deduplicated font catalog combining pinned Word defaults,
/// bundled metric twins, document font names, and OS fonts.
#[must_use]
pub fn collect_font_family_catalog(system_fonts: &[String], doc_fonts: &[String]) -> Vec<String> {
    let mut seen_lower = BTreeSet::new();
    let mut out = Vec::new();

    for family in PINNED_WORD_FONTS {
        if seen_lower.insert(family.to_ascii_lowercase()) {
            out.push((*family).to_owned());
        }
    }

    let mut extra = Vec::new();
    for raw in doc_fonts.iter().chain(system_fonts.iter()) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if seen_lower.insert(lower) {
            extra.push(trimmed.to_owned());
        }
    }
    extra.sort_by_key(|name| name.to_ascii_lowercase());
    out.extend(extra.into_iter().take(MAX_FONT_DROPDOWN_ITEMS));
    out
}

/// Collects deterministic quick-pick style previews from `session` using a pre-built [`StyleCascade`].
#[must_use]
pub fn collect_style_quick_picks_with_cascade(
    session: &EditorSession,
    cascade: &StyleCascade,
) -> Vec<StyleQuickPick> {
    let pkg = session.package();
    let base_run = cascade.doc_defaults_run_style();
    let mut defs = list_styles(pkg);
    defs.sort_by(|a, b| {
        let an = if a.name.trim().is_empty() {
            a.style_id.as_str()
        } else {
            a.name.as_str()
        };
        let bn = if b.name.trim().is_empty() {
            b.style_id.as_str()
        } else {
            b.name.as_str()
        };
        a.ui_priority
            .unwrap_or(999)
            .cmp(&b.ui_priority.unwrap_or(999))
            .then_with(|| an.cmp(bn))
            .then_with(|| a.style_id.cmp(&b.style_id))
    });

    let mut picks = Vec::new();
    for def in defs {
        if !matches!(def.kind, StyleKind::Paragraph | StyleKind::Character) || def.semi_hidden {
            continue;
        }
        let resolved_run = match def.kind {
            StyleKind::Paragraph => {
                cascade
                    .resolve_paragraph(Some(&def.style_id), None, None)
                    .default_run_style
            }
            StyleKind::Character => cascade.resolve_run(&base_run, Some(&def.style_id), None),
            StyleKind::Table | StyleKind::Numbering => continue,
        };
        let display_name = if def.name.trim().is_empty() {
            def.style_id.clone()
        } else {
            def.name.clone()
        };
        let color_rgb = resolved_run
            .color
            .map(|c| (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b));
        let lower_id = def.style_id.to_ascii_lowercase();
        let is_heading =
            lower_id.starts_with("heading") || lower_id == "title" || lower_id == "subtitle";

        picks.push(StyleQuickPick {
            style_id: def.style_id,
            display_name,
            font_family: resolved_run.font_family.as_deref().map(str::to_owned),
            font_size_pt: resolved_run.font_size_pt,
            bold: resolved_run.is_bold(),
            italic: resolved_run.is_italic(),
            color_rgb,
            is_heading,
            ui_priority: def.ui_priority.unwrap_or(999),
        });
    }
    picks
}

/// Collects deterministic quick-pick style previews from the active package via `StyleCascade`.
#[must_use]
pub fn collect_style_quick_picks(session: &EditorSession) -> Vec<StyleQuickPick> {
    let pkg = session.package();
    let theme = ThemeCatalog::from_package(pkg);
    let compat = CompatibilityProfile::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);
    collect_style_quick_picks_with_cascade(session, &cascade)
}

/// Identifies matching built-in theme color and font scheme preset IDs from `pkg`.
#[must_use]
pub fn active_theme_preset_ids(pkg: &OoxmlPackage) -> (Option<&'static str>, Option<&'static str>) {
    let theme = ThemeCatalog::from_package(pkg);
    let accent1 = theme.resolve_color("accent1");
    let accent2 = theme.resolve_color("accent2");
    let color_id = THEME_PRESETS.iter().find_map(|preset| {
        let p1 = RgbColor::from_hex(preset.accents[0]);
        let p2 = RgbColor::from_hex(preset.accents[1]);
        (accent1 == p1 && accent2 == p2).then_some(preset.id)
    });
    let major = theme.fonts().major_latin.as_deref();
    let minor = theme.fonts().minor_latin.as_deref();
    let font_id = THEME_PRESETS.iter().find_map(|preset| {
        (major == Some(preset.major_latin) && minor == Some(preset.minor_latin))
            .then_some(preset.id)
    });
    (color_id, font_id)
}

#[must_use]
pub(crate) fn lucide_15_icon(icon: IconName) -> Icon {
    Icon::default().path(lucide_icon_15px_path(icon))
}

/// Maps a [`rocx_commands::FindMatchMode`] to the shared Lucide icon used by both the Find sidepanel and Find & Replace dialog.
#[must_use]
pub(crate) const fn find_match_mode_icon(mode: rocx_commands::FindMatchMode) -> IconName {
    match mode {
        rocx_commands::FindMatchMode::Literal => IconName::Type,
        rocx_commands::FindMatchMode::Regex => IconName::Regex,
        rocx_commands::FindMatchMode::Wildcard => IconName::Asterisk,
    }
}

#[must_use]
pub(crate) fn parse_rgb_hex_u24(hex: &str) -> u32 {
    RgbColor::from_hex(hex).map_or(0x4472C4, |c| {
        (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)
    })
}

/// Maps any `SlotId` to an explicit `IconName` from `gpui_kit_assets`.
#[must_use]
pub fn slot_icon(slot_id: &str) -> IconName {
    match slot_id {
        "file.startScreen" => IconName::House,
        "file.documentLibrary" => IconName::BookOpen,
        "file.new" => IconName::FilePlus,
        "file.newFromTemplate" => IconName::FileBadge,
        "file.open" => IconName::FolderOpen,
        "file.save" => IconName::Save,
        "file.saveAs" => IconName::SavePen,
        "file.exportMarkdown" | "file.exportTxt" => IconName::FileText,
        "file.exportOdt" => IconName::FileOutput,
        "file.exportFodt" => IconName::FileBraces,
        "file.exportHwpx" => IconName::FileOutput,
        "file.exportPdf" => IconName::FileDown,
        "file.exportRtf" => IconName::FileType,
        "file.exportHtml" => IconName::FileCodeCorner,
        "file.exportEpub" => IconName::BookText,
        "file.exportMulti" => IconName::FolderOutput,
        "file.print" => IconName::Printer,
        "file.updateAttachedTemplate" => IconName::LayoutPanelTop,
        "file.exit" => IconName::LogOut,
        "edit.undo" => IconName::Undo,
        "edit.redo" => IconName::Redo,
        "edit.cut" => IconName::Scissors,
        "edit.copy" => IconName::Copy,
        "edit.paste" => IconName::ClipboardPaste,
        "edit.pastePlain" => IconName::ClipboardType,
        "edit.pasteSpecial" => IconName::ClipboardList,
        "edit.formatPainter" => IconName::Paintbrush,
        "edit.find" => IconName::Search,
        "edit.replace" => IconName::Replace,
        "edit.selectAll" => IconName::SquareDashedMousePointer,
        "text.bold" => IconName::Bold,
        "text.italic" => IconName::Italic,
        "text.underline" => IconName::Underline,
        "text.strike" => IconName::Strikethrough,
        "text.superscript" => IconName::Superscript,
        "text.subscript" => IconName::Subscript,
        "text.color" => IconName::Palette,
        "text.highlight" => IconName::Highlighter,
        "text.clearFormatting" => IconName::Eraser,
        "font.family" => IconName::Type,
        "font.size" => IconName::ALargeSmall,
        "format.font" => IconName::ALargeSmall,
        "format.paragraph" => IconName::SquarePilcrow,
        "format.tabs" => IconName::ListIndentIncrease,
        "format.bordersAndShading" => IconName::Grid2x2,
        "format.emphasisMark" => IconName::Sparkles,
        "format.ruby" => IconName::Type,
        "design.themes" => IconName::SwatchBook,
        "design.colors" => IconName::Palette,
        "design.fonts" => IconName::Type,
        "design.pageColor" => IconName::PaintBucket,
        "design.pageBorders" => IconName::Frame,
        "paragraph.alignLeft" => IconName::TextAlignStart,
        "paragraph.alignCenter" => IconName::TextAlignCenter,
        "paragraph.alignRight" => IconName::TextAlignEnd,
        "paragraph.alignJustify" => IconName::TextAlignJustify,
        "paragraph.lineSpacing" => IconName::ListChevronsUpDown,
        "paragraph.borders" => IconName::Grid3x3,
        "paragraph.listBullet" => IconName::List,
        "paragraph.listOrdered" => IconName::ListOrdered,
        "paragraph.multilevelList" => IconName::ListTree,
        "paragraph.chapterNumbering" => IconName::BookOpenText,
        "paragraph.restartNumbering" => IconName::ListRestart,
        "paragraph.continueNumbering" => IconName::ListEnd,
        "paragraph.decreaseIndent" => IconName::ListIndentDecrease,
        "paragraph.increaseIndent" => IconName::ListIndentIncrease,
        "paragraph.shading" | "table.cellFill" => IconName::PaintBucket,
        "paragraph.contextualSpacing" => IconName::ChevronsUpDown,
        "styles.gallery" | "styles.manage" => IconName::SwatchBook,
        "styles.new" => IconName::Sparkles,
        "styles.modify" => IconName::Pencil,
        "style.updateFromSelection" => IconName::RotateCw,
        "styles.inspector" => IconName::ScanEye,
        "insert.table" => IconName::Table,
        "table.properties" => IconName::TableProperties,
        "table.editTableStyle" => IconName::Table2,
        "table.cellBorders" => IconName::Grid3x3,
        "table.cellAlign" => IconName::AlignVerticalJustifyCenter,
        "table.rowHeight" => IconName::Rows3,
        "table.insertRowAbove" => IconName::BetweenHorizontalEnd,
        "table.insertRowBelow" => IconName::BetweenHorizontalStart,
        "table.insertColumnLeft" => IconName::BetweenVerticalEnd,
        "table.insertColumnRight" => IconName::BetweenVerticalStart,
        "table.deleteRow" => IconName::TableRowsSplit,
        "table.deleteColumn" => IconName::TableColumnsSplit,
        "table.mergeCells" => IconName::TableCellsMerge,
        "table.splitCell" => IconName::TableCellsSplit,
        "table.formula" => IconName::SquareFunction,
        "table.sort" => IconName::ArrowDownAZ,
        "table.convertTextToTable" => IconName::Table2,
        "table.convertTableToText" => IconName::TextAlignStart,
        "insert.image" => IconName::ImagePlus,
        "image.resize" => IconName::Scaling,
        "image.properties" => IconName::ImageUpscale,
        "image.wrap" => IconName::TextWrap,
        "image.colorMode" => IconName::Palette,
        "image.compress" => IconName::Minimize2,
        "image.resetEffects" => IconName::RotateCcw,
        "image.crop" => IconName::Crop,
        "image.rotateClockwise" => IconName::RotateCw,
        "image.flipHorizontal" => IconName::FlipHorizontal2,
        "image.flipVertical" => IconName::FlipVertical2,
        "image.delete" => IconName::ImageOff,
        "insert.hyperlink" => IconName::Link,
        "insert.bookmark" => IconName::BookmarkPlus,
        "insert.toc" | "insert.tableOfFigures" => IconName::TableOfContents,
        "insert.caption" => IconName::Tag,
        "insert.crossReference" => IconName::Link2,
        "fields.updateAll" => IconName::RotateCw,
        "insert.markIndexEntry" => IconName::BookMarked,
        "insert.markTcEntry" => IconName::BookText,
        "insert.index" => IconName::ListTree,
        "index.applyConcordance" => IconName::ScanSearch,
        "bibliography.insertCitation" => IconName::BookOpenText,
        "bibliography.manageSources" => IconName::BookOpen,
        "bibliography.style" => IconName::SwatchBook,
        "bibliography.insertBibliography" => IconName::TextQuote,
        "zotero.addEditCitation" => IconName::Quote,
        "zotero.insertBibliography" => IconName::Library,
        "zotero.refresh" => IconName::RefreshCw,
        "zotero.documentPrefs" => IconName::Settings,
        "zotero.unlinkCitations" => IconName::Unlink,
        "zotero.togglePane" => IconName::BookMarked,
        "master.manage" => IconName::BookOpenText,
        "master.convertToMaster" => IconName::SquareSplitVertical,
        "master.applyTemplateToAll" => IconName::LayoutTemplate,
        "master.showDocument" => IconName::BookOpen,
        "master.expandCollapse" => IconName::UnfoldVertical,
        "master.createSubDocument" => IconName::FileOutput,
        "master.insertSubDocument" => IconName::FilePlus,
        "master.unlinkSubDocument" => IconName::Link,
        "master.mergeSubDocuments" => IconName::FoldVertical,
        "master.splitSubDocument" => IconName::SquareSplitVertical,
        "master.toggleLock" => IconName::Lock,
        "insert.watermark" => IconName::Droplet,
        "insert.pageBreak" | "insert.sectionBreakContinuous" => IconName::SeparatorHorizontal,
        "insert.sectionBreakNextPage" => IconName::UnfoldVertical,
        "insert.sectionBreakEvenPage" | "insert.sectionBreakOddPage" => IconName::Columns2,
        "insert.header" => IconName::PanelTop,
        "insert.footer" => IconName::PanelBottom,
        "insert.pageNumber" => IconName::Hash,
        "insert.footnote" => IconName::PanelBottomOpen,
        "insert.endnote" => IconName::ListEnd,
        "insert.contentControl" => IconName::SquareDashedText,
        "form.properties" => IconName::Settings,
        "form.designMode" => IconName::FilePenLine,
        "form.prevField" => IconName::ChevronLeft,
        "form.nextField" => IconName::ChevronRight,
        "form.validateAll" => IconName::CircleCheck,
        "form.removeControl" => IconName::Trash,
        "insert.equation" => IconName::Sigma,
        "layout.columns" => IconName::Columns3,
        "layout.lineNumbers" => IconName::ListOrdered,
        "layout.hyphenation" => IconName::ListMinus,
        "layout.paragraphComposer" => IconName::TextWrap,
        "layout.margins" => IconName::PanelLeftRightDashed,
        "layout.orientation" => IconName::RectangleHorizontal,
        "layout.pageSize" => IconName::Scaling,
        "layout.pageSetup" => IconName::FileSliders,
        "view.printLayout" => IconName::LayoutTemplate,
        "view.webLayout" => IconName::Globe,
        "view.draftView" => IconName::ScrollText,
        "view.outlineView" => IconName::ListTree,
        "view.readMode" => IconName::BookOpen,
        "view.editorMode" => IconName::Pencil,
        "view.fullScreen" => IconName::Maximize,
        "view.printPreview" => IconName::ScanEye,
        "view.singlePage" => IconName::FileImage,
        "view.multiPage" => IconName::Columns2,
        "view.bookView" => IconName::BookOpenText,
        "view.hideWhitespace" => IconName::FoldVertical,
        "view.splitView" => IconName::SquareSplitVertical,
        "view.splitSideBySide" => IconName::SquareSplitHorizontal,
        "outline.promote" => IconName::ArrowLeft,
        "outline.demote" => IconName::ArrowRight,
        "outline.demoteToBody" => IconName::ChevronsRight,
        "outline.moveUp" => IconName::ArrowUp,
        "outline.moveDown" => IconName::ArrowDown,
        "view.ruler" => IconName::Ruler,
        "view.paragraphMarks" => IconName::Pilcrow,
        "view.navigationPane" => IconName::PanelLeft,
        "view.zoom_in" | "view.zoom" => IconName::ZoomIn,
        "view.zoom_out" => IconName::ZoomOut,
        "view.zoom_fit_width" => IconName::MoveHorizontal,
        "view.zoom_fit_page" => IconName::Maximize2,
        "view.zoom_optimal" => IconName::ScanSearch,
        "view.setLocale" | "tools.language" => IconName::Globe,
        "view.theme" => IconName::Contrast,
        "view.darkCanvas" => IconName::Moon,
        "view.gridlines" => IconName::Grid3x3,
        "view.snapToGrid" => IconName::Magnet,
        "view.baselineGrid" => IconName::Baseline,
        "view.boundaries" => IconName::SquareDashed,
        "view.gridConfig" => IconName::RulerDimensionLine,
        "view.chrome_mode" => IconName::PanelRight,
        "view.direction" => IconName::ArrowLeftRight,
        "tools.spelling" => IconName::SpellCheck,
        "tools.compliance" => IconName::CheckCheck,
        "tools.languagesOverview" => IconName::Languages,
        "tools.thesaurus" => IconName::BookSearch,
        "tools.dictionaries" => IconName::BookA,
        "tools.wordCount" => IconName::BookOpen,
        "tools.fontViewer" => IconName::ALargeSmall,
        "tools.mailMerge" => IconName::FileOutput,
        "review.track_changes" => IconName::FilePenLine,
        "review.markup_mode" => IconName::Eye,
        "review.show_markup" | "review.reviewer_filter" => IconName::ListFilter,
        "review.reviewing_pane" => IconName::PanelRight,
        "review.accept" => IconName::Check,
        "review.accept_next" => IconName::CircleCheck,
        "review.accept_all" => IconName::CheckCheck,
        "review.reject" => IconName::X,
        "review.reject_next" => IconName::CircleX,
        "review.reject_all" => IconName::Trash,
        "review.prev_change" => IconName::ArrowLeft,
        "review.next_change" => IconName::ArrowRight,
        "comment.new" => IconName::MessageSquarePlus,
        "comment.delete" => IconName::MessageSquareX,
        "comment.prev" => IconName::ChevronLeft,
        "comment.next" => IconName::ChevronRight,
        "comment.show_pane" => IconName::MessagesSquare,
        "compare.documents" => IconName::GitCompareArrows,
        "review.merge" => IconName::GitMerge,
        "review.inspectPrivacy" => IconName::ShieldCheck,
        "review.redact" => IconName::ShieldAlert,
        "review.redactSelection" => IconName::EyeOff,
        "review.redactArea" => IconName::SquareDashed,
        "review.redactPreview" => IconName::Eye,
        "review.redactExportPdf" => IconName::FileDown,
        "version.history" => IconName::FileClock,
        "version.save_named" => IconName::SavePlus,
        "review.protectDocument" => IconName::Lock,
        "file.properties" => IconName::FileSliders,
        "app.settings" => IconName::Settings,
        "window.newWindow" | "view.newWindow" => IconName::AppWindow,
        "help.onlineHelp" => IconName::CircleQuestionMark,
        "help.howTo" => IconName::BookOpenText,
        "help.checkForUpdates" => IconName::RefreshCw,
        "help.about" => IconName::Info,
        "edit.goTo" => IconName::TextSearch,
        "insert.symbol" => IconName::Omega,
        "insert.dropCap" => IconName::TextInitial,
        "view.uiScale" => IconName::Maximize2,
        "view.styleSpotlight" => IconName::Palette,
        "view.languageTags" => IconName::Languages,
        "view.ribbonCollapsed" => IconName::FoldVertical,
        "headerFooter.totalPages" => IconName::FileDigit,
        "headerFooter.insertDate" => IconName::Calendar,
        "headerFooter.goToHeader" => IconName::ArrowUp,
        "headerFooter.goToFooter" => IconName::ArrowDown,
        "headerFooter.prevSection" => IconName::ChevronLeft,
        "headerFooter.nextSection" => IconName::ChevronRight,
        "headerFooter.differentFirstPage" | "headerFooter.differentOddEven" => IconName::Columns2,
        "headerFooter.linkToPrevious" => IconName::Link,
        "headerFooter.headerDistance" | "headerFooter.footerDistance" => IconName::Ruler,
        "headerFooter.removeHeader" | "headerFooter.removeFooter" | "equation.remove" => {
            IconName::Trash
        }
        "headerFooter.close" => IconName::X,
        "equation.edit" => IconName::Pencil,
        "equation.fraction" => IconName::Divide,
        "equation.sqrt" => IconName::Radical,
        "equation.integral" => IconName::SquareFunction,
        "equation.sum" => IconName::Sigma,
        "equation.matrix" => IconName::Grid2x2,
        "equation.brackets" => IconName::Parentheses,
        "equation.superscript" => IconName::Superscript,
        "equation.subscript" => IconName::Subscript,
        "insert.shape" => IconName::Shapes,
        "insert.smartArt" => IconName::Workflow,
        "insert.barcode" => IconName::QrCode,
        "insert.oleObject" => IconName::Paperclip,
        "insert.media" => IconName::Film,
        "insert.textBox" => IconName::TextCursorInput,
        "shape.properties" => IconName::SquareDashed,
        "shape.fillColor" => IconName::PaintBucket,
        "shape.outlineColor" => IconName::Palette,
        "shape.outlineDash" => IconName::Minus,
        "shape.editText" => IconName::Pencil,
        "shape.linkTextBox" => IconName::Link,
        "shape.unlinkTextBox" => IconName::Unlink,
        "shape.wrap" => IconName::TextWrap,
        "shape.rotateClockwise" => IconName::RotateCw,
        "shape.flipHorizontal" => IconName::FlipHorizontal2,
        "shape.flipVertical" => IconName::FlipVertical2,
        "shape.resize" => IconName::Scaling,
        "shape.delete" => IconName::Trash,
        _ => IconName::SlidersHorizontal,
    }
}

/// Builds accessible tooltip text appending the engine's localized disabled reason when blocked.
#[must_use]
pub fn slot_tooltip_text(slot: &ProjectedSlot) -> String {
    if !slot.state.enabled && !slot.state.disabled_reason.is_empty() {
        format!("{} — {}", slot.label, slot.state.disabled_reason)
    } else if let Some(ref tip) = slot.tooltip {
        tip.clone()
    } else {
        slot.label.clone()
    }
}

/// Default scalar payload passed when invoking simple `Icon` buttons directly.
#[must_use]
pub fn default_param_for_slot(slot_id: &str) -> Option<Value> {
    match slot_id {
        "insert.table" => Some(json!({ "rows": 2, "cols": 2, "insertAfter": true })),
        "text.color" => Some(json!("000000")),
        "text.highlight" => Some(json!("yellow")),
        "paragraph.shading" => Some(json!("F3F4F6")),
        "table.cellFill" => Some(json!("D9E1F2")),
        "shape.fillColor" => Some(json!("4F81BD")),
        "shape.outlineColor" => Some(json!("2F5597")),
        _ => None,
    }
}
