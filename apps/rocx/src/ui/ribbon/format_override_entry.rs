use super::*;

/// Returns the scrollable content width inside a Navigation viewport after reserving the scrollbar gutter.
#[must_use]
pub(crate) fn nav_scroll_content_width_px(viewport_width_px: f32) -> f32 {
    if !viewport_width_px.is_finite() {
        return 0.0;
    }
    (viewport_width_px - NAV_SCROLLBAR_GUTTER_PX).max(0.0)
}

/// Returns total right padding in logical pixels needed to keep scrollable row text clear of the overlay scrollbar.
#[must_use]
pub(crate) fn nav_scroll_content_padding_right_px(base_pad_px: f32) -> f32 {
    if !base_pad_px.is_finite() {
        return NAV_SCROLLBAR_GUTTER_PX;
    }
    base_pad_px.max(0.0) + NAV_SCROLLBAR_GUTTER_PX
}

/// Returns visible Ribbon tabs ordered by `RIBBON_TABS`, hiding contextual tabs unless active.
#[must_use]
pub fn visible_ribbon_tabs(
    session: &EditorSession,
    chrome: &DesktopChromeState,
) -> Vec<ProjectedRibbonTab> {
    HostChromeRouter::project_ribbon_tabs(session, chrome)
}

/// Applies one Style Gallery chip (`"styles.gallery"` -> `"style.apply"` command) through the host router.
pub fn apply_style_gallery_chip(
    state: &mut DocumentWindowState,
    style_id: &str,
    callbacks: &mut dyn ChromeHostCallbacks,
) -> ChromeActivationResult {
    HostChromeRouter::activate_slot(
        state,
        "styles.gallery",
        Some(Value::String(style_id.to_owned())),
        callbacks,
    )
}

/// Clears direct formatting through `"text.clearFormatting"` via the host chrome router.
pub fn apply_clear_direct_formatting(
    state: &mut DocumentWindowState,
    callbacks: &mut dyn ChromeHostCallbacks,
) -> ChromeActivationResult {
    HostChromeRouter::activate_slot(state, "text.clearFormatting", None, callbacks)
}

/// Filters recent files so symlinks and out-of-root paths in confined sandboxes are never exposed.
#[must_use]
pub fn filter_recent_files_for_sandbox(
    recent_files: &[PathBuf],
    sandbox: &PathSandbox,
) -> Vec<PathBuf> {
    let mut visible = Vec::new();
    for path in recent_files.iter().take(MAX_RECENT_FILES) {
        if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            continue;
        }
        if !sandbox.is_confined() || sandbox.resolve_read_path(path).is_ok() {
            visible.push(path.clone());
        }
    }
    visible
}

/// Scans personal `.dotx` templates inside `profile.templates_dir()`, gated by `PathSandbox`.
#[must_use]
pub fn load_backstage_personal_templates(
    profile: &ProfilePaths,
    sandbox: &PathSandbox,
) -> Vec<PathBuf> {
    scan_personal_templates(profile, sandbox)
}

/// Scans personal `.dotx` templates inside `profile.locale_templates_dir(lang_tag)`, gated by `PathSandbox`.
#[must_use]
pub fn load_backstage_personal_templates_for_language(
    profile: &ProfilePaths,
    sandbox: &PathSandbox,
    lang_tag: &str,
) -> Vec<PathBuf> {
    scan_personal_templates_for_language(profile, sandbox, lang_tag)
}

/// Collects Navigation Pane headings (`Heading 1`..`Heading 6` / `w:outlineLvl`) and page count.
#[must_use]
pub fn collect_navigation_outline(layout: &DocumentLayout) -> NavigationOutlineModel {
    collect_navigation_outline_with_stats(layout, &[])
}

/// Collects Navigation Pane headings with precomputed per-heading word and character counts.
#[must_use]
pub fn collect_navigation_outline_with_stats(
    layout: &DocumentLayout,
    stats: &[HeadingCountStats],
) -> NavigationOutlineModel {
    let headings = layout
        .toc_entries
        .iter()
        .filter(|entry| entry.tc_identifier.is_none() && (1..=9).contains(&entry.level))
        .map(|entry| {
            let (word_count, char_count) = stats
                .iter()
                .find(|s| s.target_paragraph_id == entry.target_paragraph_id)
                .map_or((0, 0), |s| (s.word_count, s.char_count));
            NavigationHeadingItem {
                title: entry.title.clone(),
                level: entry.level,
                page_index: entry.page_index,
                page_number: entry.page_number.clone(),
                target_paragraph_id: entry.target_paragraph_id,
                word_count,
                char_count,
            }
        })
        .collect();

    NavigationOutlineModel {
        headings,
        total_pages: layout.pages.len().max(1),
    }
}

/// Moves the editor caret to the start of `target_paragraph_id` in the body story.
pub fn jump_caret_to_heading(
    session: &mut EditorSession,
    target_paragraph_id: NodeId,
) -> Result<(), CommandError> {
    if find_element_in_part(session.package().main_part(), target_paragraph_id).is_none() {
        return Err(CommandError::BadRequest(format!(
            "heading paragraph `{target_paragraph_id:?}` no longer exists"
        )));
    }
    let pos = CaretPosition {
        part_id: session.package().main_part_id().clone(),
        paragraph_id: target_paragraph_id,
        utf16_offset: 0,
    };
    session.set_selection(rocx_commands::DocumentSelection::collapsed(
        StoryScope::Body,
        pos,
    ))?;
    Ok(())
}

pub(super) fn first_body_paragraph_on_page(
    page: &PageLayout,
    main_part_id: &PartId,
) -> Option<NodeId> {
    for col in page.columns.iter() {
        for block in col.blocks.iter() {
            if let BlockBox::Paragraph(para) = block
                && &para.part_id == main_part_id
            {
                return Some(para.paragraph_id);
            }
        }
    }
    None
}

/// Jumps caret to the first paragraph of `page_index` (when present) and returns target page Y offset in pt.
pub fn jump_caret_to_page(
    session: &mut EditorSession,
    layout: &DocumentLayout,
    page_index: usize,
) -> Result<f64, CommandError> {
    let page = layout.pages.get(page_index).ok_or_else(|| {
        CommandError::BadRequest(format!("page index `{page_index}` out of range"))
    })?;
    let main_id = session.package().main_part_id().clone();
    if let Some(para_id) = first_body_paragraph_on_page(page, &main_id) {
        let _ = jump_caret_to_heading(session, para_id);
    }
    let mut y_pt = 0.0f64;
    for prev in layout.pages.iter().take(page_index) {
        y_pt += prev.height_pt + 20.0;
    }
    Ok(y_pt)
}

/// Executes Navigation Quick Find and returns matched story/comment hits or a user-facing error.
pub fn compute_quick_find_matches(
    session: &EditorSession,
    req: &QuickFindRequest<'_>,
) -> Result<Vec<FindMatch>, String> {
    if req.query.is_empty() {
        return Ok(Vec::new());
    }
    let scope = if req.search_comments {
        FindScope::DocumentAndComments
    } else {
        FindScope::ActiveStory
    };
    find_all(
        session,
        req.query,
        &FindOptions {
            match_case: req.match_case,
            whole_word: req.whole_word,
            wrap: true,
            story: None,
            match_mode: req.match_mode,
            scope,
            ..Default::default()
        },
    )
    .map_err(|err| err.to_string())
}

/// Moves selection in `session` to highlight a [`FindMatch`] hit precisely by UTF-16 offset,
/// or activates the matched comment and selects its document anchor when `hit.comment_id` is set.
pub fn jump_selection_to_find_match(
    session: &mut EditorSession,
    hit: &FindMatch,
) -> Result<(), CommandError> {
    if let Some(comment_id) = hit.comment_id.as_deref() {
        let _ = crate::ui::review_panes::jump_to_comment(session, comment_id);
        return Ok(());
    }
    session.set_active_comment_id(None);
    let start_utf16 = u32::try_from(hit.start_utf16).unwrap_or(0);
    let end_utf16 = u32::try_from(hit.end_utf16).unwrap_or(start_utf16);
    let anchor = CaretPosition {
        part_id: hit.part_id.clone(),
        paragraph_id: hit.paragraph_id,
        utf16_offset: start_utf16,
    };
    let focus = CaretPosition {
        part_id: hit.part_id.clone(),
        paragraph_id: hit.paragraph_id,
        utf16_offset: end_utf16,
    };
    let sel = rocx_commands::DocumentSelection::new(hit.story.clone(), anchor, focus)?;
    session.set_selection(sel)
}

/// Builds the explicit user-confirmation payload for Backstage's `Update Attached Template` action.
#[must_use]
pub fn backstage_update_template_payload(profile: &ProfilePaths, sandbox: &PathSandbox) -> Value {
    let mut map = serde_json::Map::new();
    map.insert("confirm".to_owned(), Value::Bool(true));
    if let Some(tpl_dir) = confined_templates_dir(profile, sandbox) {
        map.insert(
            "templatesDir".to_owned(),
            Value::String(tpl_dir.to_string_lossy().into_owned()),
        );
    }
    Value::Object(map)
}

pub(super) fn yes_no_label(on: bool, cat: &Catalog) -> String {
    if on {
        cat.translate("contentControl.inspectorPanel.yes")
    } else {
        cat.translate("contentControl.inspectorPanel.no")
    }
}

pub(super) fn attr_bool_on(val: Option<&str>) -> bool {
    val.is_none_or(|v| v != "0" && v != "false")
}

pub(super) fn format_pt_from_twips(raw: &str, pt_unit: &str) -> String {
    raw.parse::<f64>()
        .map_or_else(|_| raw.to_owned(), |v| format!("{:.1} {pt_unit}", v / 20.0))
}

pub(super) fn format_pt_from_half_pt(raw: &str, pt_unit: &str) -> String {
    raw.parse::<f64>()
        .map_or_else(|_| raw.to_owned(), |v| format!("{:.1} {pt_unit}", v / 2.0))
}

pub(super) fn format_jc_label(raw: &str, cat: &Catalog) -> String {
    match raw {
        "left" | "start" => cat.translate("revisions.formattingDetails.left"),
        "center" => cat.translate("revisions.formattingDetails.center"),
        "right" | "end" => cat.translate("revisions.formattingDetails.right"),
        "both" => cat.translate("revisions.formattingDetails.both"),
        "distribute" => cat.translate("styleInspector.alignDistribute"),
        "lowKashida" => cat.translate("styleInspector.alignKashidaLow"),
        "mediumKashida" => cat.translate("styleInspector.alignKashidaMedium"),
        "highKashida" => cat.translate("styleInspector.alignKashidaHigh"),
        "thaiDistribute" => cat.translate("styleInspector.alignThaiDistribute"),
        _ => raw.to_owned(),
    }
}

pub(super) fn format_paragraph_alignment(align: ParagraphAlignment, cat: &Catalog) -> String {
    match align {
        ParagraphAlignment::Left => cat.translate("revisions.formattingDetails.left"),
        ParagraphAlignment::Center => cat.translate("revisions.formattingDetails.center"),
        ParagraphAlignment::Right => cat.translate("revisions.formattingDetails.right"),
        ParagraphAlignment::Both => cat.translate("revisions.formattingDetails.both"),
        ParagraphAlignment::Distribute => cat.translate("styleInspector.alignDistribute"),
        ParagraphAlignment::LowKashida => cat.translate("styleInspector.alignKashidaLow"),
        ParagraphAlignment::MediumKashida => cat.translate("styleInspector.alignKashidaMedium"),
        ParagraphAlignment::HighKashida => cat.translate("styleInspector.alignKashidaHigh"),
        ParagraphAlignment::ThaiDistribute => cat.translate("styleInspector.alignThaiDistribute"),
    }
}

pub(super) fn format_color_hex(raw: &str, cat: &Catalog) -> String {
    if raw.eq_ignore_ascii_case("auto") {
        cat.translate("revisions.formattingDetails.auto")
    } else if raw.eq_ignore_ascii_case("clear") || raw.eq_ignore_ascii_case("none") {
        cat.translate("colorPicker.noColor")
    } else if raw.len() == 6 && raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        format!("#{raw}")
    } else {
        raw.to_owned()
    }
}

pub(super) fn format_line_spacing_value(
    el: &OoxmlElement,
    raw: &str,
    cat: &Catalog,
    pt_unit: &str,
) -> String {
    let Ok(val) = raw.parse::<f64>() else {
        return raw.to_owned();
    };
    match el.wml_attr("lineRule") {
        Some("exact") => {
            let pt = format!("{:.1}", val / 20.0);
            cat.format("lineSpacing.exactlyPoints", &[("value", pt.as_str())])
                .unwrap_or_else(|_| format!("{pt} {pt_unit}"))
        }
        Some("atLeast") => {
            let pt = format!("{:.1}", val / 20.0);
            cat.format("lineSpacing.atLeastPoints", &[("value", pt.as_str())])
                .unwrap_or_else(|_| format!("{pt} {pt_unit}"))
        }
        _ => format!("{:.2}x", val / 240.0),
    }
}

pub(super) fn append_spacing_overrides(
    el: &OoxmlElement,
    cat: &Catalog,
    pt_unit: &str,
    out: &mut Vec<(String, String)>,
) {
    if let Some(before) = el.wml_attr("before") {
        out.push((
            cat.translate("revisions.formattingDetails.spaceBefore"),
            format_pt_from_twips(before, pt_unit),
        ));
    } else if el
        .wml_attr("beforeAutospacing")
        .is_some_and(|v| attr_bool_on(Some(v)))
    {
        out.push((
            cat.translate("revisions.formattingDetails.spaceBefore"),
            cat.translate("revisions.formattingDetails.auto"),
        ));
    }
    if let Some(after) = el.wml_attr("after") {
        out.push((
            cat.translate("revisions.formattingDetails.spaceAfter"),
            format_pt_from_twips(after, pt_unit),
        ));
    } else if el
        .wml_attr("afterAutospacing")
        .is_some_and(|v| attr_bool_on(Some(v)))
    {
        out.push((
            cat.translate("revisions.formattingDetails.spaceAfter"),
            cat.translate("revisions.formattingDetails.auto"),
        ));
    }
    if let Some(line) = el.wml_attr("line") {
        out.push((
            cat.translate("dialogs.paragraph.lineSpacing"),
            format_line_spacing_value(el, line, cat, pt_unit),
        ));
    }
}

pub(super) fn append_indent_overrides(
    el: &OoxmlElement,
    cat: &Catalog,
    pt_unit: &str,
    out: &mut Vec<(String, String)>,
) {
    if let Some(left) = el.wml_attr("left").or_else(|| el.wml_attr("start")) {
        out.push((
            cat.translate("revisions.formattingDetails.leftIndent"),
            format_pt_from_twips(left, pt_unit),
        ));
    }
    if let Some(right) = el.wml_attr("right").or_else(|| el.wml_attr("end")) {
        out.push((
            cat.translate("revisions.formattingDetails.rightIndent"),
            format_pt_from_twips(right, pt_unit),
        ));
    }
    if let Some(first) = el.wml_attr("firstLine") {
        out.push((
            cat.translate("revisions.formattingDetails.firstLineIndent"),
            format_pt_from_twips(first, pt_unit),
        ));
    }
    if let Some(hanging) = el.wml_attr("hanging") {
        out.push((
            cat.translate("revisions.formattingDetails.hangingIndent"),
            format_pt_from_twips(hanging, pt_unit),
        ));
    }
}

pub(super) fn format_pbdr_summary(el: &OoxmlElement, cat: &Catalog) -> String {
    let mut edges = Vec::new();
    for child in &el.children {
        let Some(edge_el) = child.as_element() else {
            continue;
        };
        if matches!(edge_el.wml_attr("val"), Some("none" | "nil")) {
            continue;
        }
        let label = match edge_el.local_name.as_ref() {
            "top" => cat.translate("table.borders.top"),
            "bottom" => cat.translate("table.borders.bottom"),
            "left" => cat.translate("table.borders.left"),
            "right" => cat.translate("table.borders.right"),
            other => other.to_owned(),
        };
        edges.push(label);
    }
    if edges.is_empty() {
        cat.translate("table.borders.none")
    } else {
        edges.join(", ")
    }
}

pub(super) fn format_tabs_summary(el: &OoxmlElement, pt_unit: &str) -> String {
    let positions: Vec<String> = el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|c| c.is_wml("tab"))
        .filter_map(|t| t.wml_attr("pos"))
        .map(|pos| format_pt_from_twips(pos, pt_unit))
        .collect();
    positions.join(", ")
}

pub(super) fn push_simple_p_override(
    tag: &str,
    el: &OoxmlElement,
    cat: &Catalog,
    out: &mut Vec<(String, String)>,
) {
    let on = attr_bool_on(el.wml_attr("val"));
    let pair = match tag {
        "jc" => (
            cat.translate("revisions.formattingDetails.alignment"),
            el.wml_attr("val")
                .map_or_else(String::new, |v| format_jc_label(v, cat)),
        ),
        "shd" => (
            cat.translate("desktop.paragraphShading"),
            format_color_hex(el.wml_attr("fill").unwrap_or("auto"), cat),
        ),
        "bidi" => (
            cat.translate("revisions.formattingDetails.direction"),
            if on {
                cat.translate("revisions.formattingDetails.rtl")
            } else {
                cat.translate("revisions.formattingDetails.ltr")
            },
        ),
        "contextualSpacing" => (
            cat.translate("dialogs.paragraph.contextualSpacing"),
            yes_no_label(on, cat),
        ),
        "keepNext" => (
            cat.translate("dialogs.paragraph.keepNext"),
            yes_no_label(on, cat),
        ),
        "keepLines" => (
            cat.translate("dialogs.paragraph.keepLines"),
            yes_no_label(on, cat),
        ),
        "widowControl" => (
            cat.translate("dialogs.paragraph.widowControl"),
            yes_no_label(on, cat),
        ),
        "pageBreakBefore" => (
            cat.translate("dialogs.paragraph.pageBreakBefore"),
            yes_no_label(on, cat),
        ),
        "pBdr" => (
            cat.translate("table.borders.tooltip"),
            format_pbdr_summary(el, cat),
        ),
        "numPr" => (
            cat.translate("formattingBar.groups.listFormatting"),
            yes_no_label(true, cat),
        ),
        "outlineLvl" => (
            cat.translate("styleInspector.outlineLevel"),
            el.wml_attr("val")
                .and_then(|v| v.parse::<u8>().ok())
                .map_or_else(|| "1".to_owned(), |l| (u16::from(l) + 1).to_string()),
        ),
        other => (
            other.to_owned(),
            el.wml_attr("val")
                .map(str::to_owned)
                .unwrap_or_else(|| yes_no_label(true, cat)),
        ),
    };
    out.push(pair);
}

pub(super) fn collect_direct_p_overrides(
    ppr: &OoxmlElement,
    cat: &Catalog,
) -> Vec<(String, String)> {
    let pt_unit = cat.translate("revisions.formattingDetails.points");
    let mut out = Vec::new();
    for node in &ppr.children {
        let OoxmlNode::Element(el) = node else {
            continue;
        };
        let tag = el.local_name.as_ref();
        match tag {
            "pStyle" | "rPr" | "pPrChange" => {}
            "spacing" => append_spacing_overrides(el, cat, &pt_unit, &mut out),
            "ind" => append_indent_overrides(el, cat, &pt_unit, &mut out),
            "tabs" => {
                let summary = format_tabs_summary(el, &pt_unit);
                if !summary.is_empty() {
                    out.push((cat.translate("dialogs.paragraph.tabStops"), summary));
                }
            }
            _ => push_simple_p_override(tag, el, cat, &mut out),
        }
    }
    out
}

pub(super) fn format_underline_val(val: &str, cat: &Catalog) -> String {
    match val {
        "none" => cat.translate("revisions.formattingDetails.none"),
        "single" => cat.translate("revisions.formattingDetails.single"),
        "double" => cat.translate("revisions.formattingDetails.double"),
        other => other.to_owned(),
    }
}

pub(super) fn format_vert_align_val(val: &str, cat: &Catalog) -> String {
    match val {
        "superscript" => cat.translate("formattingBar.superscript"),
        "subscript" => cat.translate("formattingBar.subscript"),
        "baseline" => cat.translate("revisions.formattingDetails.default"),
        other => other.to_owned(),
    }
}

pub(super) fn format_run_override_entry<'a, F, H>(
    tag: &str,
    attr: F,
    has_sibling: H,
    cat: &Catalog,
    pt_unit: &str,
) -> Option<(String, String)>
where
    F: Fn(&str) -> Option<&'a str>,
    H: Fn(&str) -> bool,
{
    match tag {
        "rStyle" | "rPrChange" => None,
        "szCs" if has_sibling("sz") => None,
        "bCs" if has_sibling("b") => None,
        "iCs" if has_sibling("i") => None,
        "rFonts" => {
            let fam = attr("ascii")
                .or_else(|| attr("hAnsi"))
                .or_else(|| attr("cs"))
                .or_else(|| attr("eastAsia"))
                .or_else(|| attr("asciiTheme"))?;
            Some((
                cat.translate("revisions.formattingDetails.fontFamily"),
                fam.to_owned(),
            ))
        }
        "sz" | "szCs" => Some((
            cat.translate("revisions.formattingDetails.fontSize"),
            format_pt_from_half_pt(attr("val")?, pt_unit),
        )),
        "b" | "bCs" => Some((
            cat.translate("revisions.formattingDetails.bold"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "i" | "iCs" => Some((
            cat.translate("revisions.formattingDetails.italic"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "u" => Some((
            cat.translate("revisions.formattingDetails.underline"),
            format_underline_val(attr("val").unwrap_or("single"), cat),
        )),
        "strike" => Some((
            cat.translate("revisions.formattingDetails.strike"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "dstrike" => Some((
            cat.translate("revisionMarkup.values.doubleStrikethrough"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "color" => Some((
            cat.translate("revisions.formattingDetails.color"),
            format_color_hex(attr("val").unwrap_or("auto"), cat),
        )),
        "highlight" => Some((
            cat.translate("revisions.formattingDetails.highlight"),
            format_color_hex(attr("val").unwrap_or("none"), cat),
        )),
        "vertAlign" => Some((
            cat.translate("formattingBar.groups.script"),
            format_vert_align_val(attr("val").unwrap_or("baseline"), cat),
        )),
        "caps" => Some((
            cat.translate("styleInspector.allCaps"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "smallCaps" => Some((
            cat.translate("styleInspector.smallCaps"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "spacing" => Some((
            cat.translate("styleInspector.characterSpacing"),
            format_pt_from_twips(attr("val")?, pt_unit),
        )),
        "w" => Some((
            cat.translate("styleInspector.horizontalScale"),
            format!("{}%", attr("val")?),
        )),
        "position" => Some((
            cat.translate("styleInspector.baselineShift"),
            format_pt_from_half_pt(attr("val")?, pt_unit),
        )),
        "kern" => Some((
            cat.translate("styleInspector.kerning"),
            format_pt_from_half_pt(attr("val")?, pt_unit),
        )),
        "rtl" => Some((
            cat.translate("revisions.formattingDetails.direction"),
            if attr_bool_on(attr("val")) {
                cat.translate("revisions.formattingDetails.rtl")
            } else {
                cat.translate("revisions.formattingDetails.ltr")
            },
        )),
        "lang" => {
            let lang = attr("val")
                .or_else(|| attr("eastAsia"))
                .or_else(|| attr("bidi"))?;
            Some((cat.translate("styleInspector.language"), lang.to_owned()))
        }
        "vanish" => Some((
            cat.translate("revisionMarkup.values.hidden"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "emboss" => Some((
            cat.translate("styleInspector.emboss"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "imprint" => Some((
            cat.translate("styleInspector.imprint"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "outline" => Some((
            cat.translate("shape.pane.outline"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "shadow" => Some((
            cat.translate("styleInspector.shadow"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "shd" => Some((
            cat.translate("desktop.paragraphShading"),
            format_color_hex(attr("fill").unwrap_or("auto"), cat),
        )),
        other => Some((
            other.to_owned(),
            attr("val")
                .map(str::to_owned)
                .unwrap_or_else(|| yes_no_label(true, cat)),
        )),
    }
}

pub(super) fn collect_direct_r_overrides_elem(
    rpr: &OoxmlElement,
    cat: &Catalog,
) -> Vec<(String, String)> {
    let pt_unit = cat.translate("revisions.formattingDetails.points");
    let has_sibling = |name: &str| find_wml_child(rpr, name).is_some();
    let mut out = Vec::new();
    for node in &rpr.children {
        let OoxmlNode::Element(el) = node else {
            continue;
        };
        let attr = |key: &str| el.wml_attr(key);
        if let Some(entry) =
            format_run_override_entry(el.local_name.as_ref(), attr, has_sibling, cat, &pt_unit)
        {
            out.push(entry);
        }
    }
    out
}

pub(super) fn collect_direct_r_overrides_props(
    props: &[OoxmlProperty],
    cat: &Catalog,
) -> Vec<(String, String)> {
    let pt_unit = cat.translate("revisions.formattingDetails.points");
    let has_sibling = |name: &str| props.iter().any(|p| p.local_name == name);
    let mut out = Vec::new();
    for prop in props {
        let attr = |key: &str| prop.attributes.get(key).map(String::as_str);
        if let Some(entry) =
            format_run_override_entry(&prop.local_name, attr, has_sibling, cat, &pt_unit)
        {
            out.push(entry);
        }
    }
    out
}
