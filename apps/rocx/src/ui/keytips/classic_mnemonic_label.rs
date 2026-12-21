use super::*;

/// Returns the deterministic top-bar KeyTip code for Ribbon `tab_id`.
#[must_use]
pub fn tab_keytip_code(tab_id: &str) -> Option<&'static str> {
    Some(match tab_id {
        "file" => "F",
        "home" => "H",
        "insert" => "N",
        "design" => "G",
        "layout" => "P",
        "references" => "S",
        "review" => "R",
        "tools" => "T",
        "view" => "W",
        "table" => "JT",
        "picture" => "JP",
        "headerFooter" => "JH",
        "equation" => "JE",
        "shape" => "JD",
        _ => return None,
    })
}

/// Returns QAT KeyTip entries (`1..9`) for sanitized QAT slots.
#[must_use]
pub fn qat_keytip_entries(qat_slots: &[String]) -> Vec<KeyTipEntry> {
    sanitize_qat_slots(qat_slots)
        .into_iter()
        .take(QAT_KEYTIP_CODES.len())
        .enumerate()
        .filter_map(|(idx, raw_id)| {
            let code = *QAT_KEYTIP_CODES.get(idx)?;
            let desc = slot_descriptor(&raw_id)?;
            Some(KeyTipEntry {
                code,
                target: desc.id,
            })
        })
        .collect()
}

/// Returns top-bar Ribbon tab KeyTip entries for `visible_tab_ids`.
#[must_use]
pub fn tab_keytip_entries(visible_tab_ids: &[&'static str]) -> Vec<KeyTipEntry> {
    visible_tab_ids
        .iter()
        .filter_map(|&tab_id| {
            tab_keytip_code(tab_id).map(|code| KeyTipEntry {
                code,
                target: tab_id,
            })
        })
        .collect()
}

/// Returns all per-slot KeyTip entries for Ribbon `tab_id`.
#[must_use]
pub fn tab_slot_keytip_entries(tab_id: &str) -> &'static [KeyTipEntry] {
    match tab_id {
        "file" => FILE_SLOT_KEYTIPS,
        "home" => HOME_SLOT_KEYTIPS,
        "insert" => INSERT_SLOT_KEYTIPS,
        "design" => DESIGN_SLOT_KEYTIPS,
        "layout" => LAYOUT_SLOT_KEYTIPS,
        "references" => REFERENCES_SLOT_KEYTIPS,
        "review" => REVIEW_SLOT_KEYTIPS,
        "tools" => TOOLS_SLOT_KEYTIPS,
        "view" => VIEW_SLOT_KEYTIPS,
        "table" => TABLE_SLOT_KEYTIPS,
        "picture" => PICTURE_SLOT_KEYTIPS,
        "headerFooter" => HEADER_FOOTER_SLOT_KEYTIPS,
        "equation" => EQUATION_SLOT_KEYTIPS,
        "shape" => SHAPE_SLOT_KEYTIPS,
        _ => &[],
    }
}

/// Returns the deterministic KeyTip code for `slot_id` inside Ribbon `tab_id`.
#[must_use]
pub fn ribbon_slot_keytip(tab_id: &str, slot_id: &str) -> Option<&'static str> {
    tab_slot_keytip_entries(tab_id)
        .iter()
        .find(|entry| entry.target == slot_id)
        .map(|entry| entry.code)
}

pub(super) fn normalize_keytip_char(key_input: &str) -> Option<char> {
    let trimmed = key_input.trim();
    let mut chars = trimmed.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    ch.is_ascii_alphanumeric().then(|| ch.to_ascii_uppercase())
}

pub(super) fn resolve_top_bar_step(
    state: &mut KeyTipState,
    candidate: &str,
    qat_slots: &[String],
    visible_tab_ids: &[&'static str],
    vis: &FeatureVisibility,
) -> KeyTipStepOutcome {
    let visible_qat: Vec<String> = qat_slots
        .iter()
        .filter(|id| vis.is_slot_visible(id))
        .cloned()
        .collect();
    let qat = qat_keytip_entries(&visible_qat);
    if let Some(hit) = qat.iter().find(|entry| entry.code == candidate) {
        state.reset();
        return KeyTipStepOutcome::ActivateSlot(hit.target);
    }
    let tabs = tab_keytip_entries(visible_tab_ids);
    if let Some(hit) = tabs.iter().find(|entry| entry.code == candidate) {
        if hit.target == "file" {
            state.reset();
        } else {
            state.layer = KeyTipLayer::TabCommands(hit.target);
            state.buffer.clear();
        }
        return KeyTipStepOutcome::SelectTab(hit.target);
    }
    let has_prefix = qat.iter().any(|e| e.code.starts_with(candidate))
        || tabs.iter().any(|e| e.code.starts_with(candidate));
    if has_prefix {
        state.buffer.clear();
        state.buffer.push_str(candidate);
        KeyTipStepOutcome::Buffering
    } else {
        KeyTipStepOutcome::NoMatch
    }
}

pub(super) fn resolve_tab_commands_step(
    state: &mut KeyTipState,
    tab_id: &'static str,
    candidate: &str,
    vis: &FeatureVisibility,
) -> KeyTipStepOutcome {
    let entries: Vec<&KeyTipEntry> = tab_slot_keytip_entries(tab_id)
        .iter()
        .filter(|entry| vis.is_slot_visible(entry.target))
        .collect();
    if let Some(hit) = entries.iter().find(|entry| entry.code == candidate) {
        state.reset();
        return KeyTipStepOutcome::ActivateSlot(hit.target);
    }
    if entries.iter().any(|e| e.code.starts_with(candidate)) {
        state.buffer.clear();
        state.buffer.push_str(candidate);
        KeyTipStepOutcome::Buffering
    } else {
        KeyTipStepOutcome::NoMatch
    }
}

/// Advances `state` by one key input (`"escape"` or ASCII alphanumeric KeyTip letter/digit).
pub fn resolve_keytip_step(
    state: &mut KeyTipState,
    key_input: &str,
    qat_slots: &[String],
    visible_tab_ids: &[&'static str],
) -> KeyTipStepOutcome {
    resolve_keytip_step_for_visibility(
        state,
        key_input,
        qat_slots,
        visible_tab_ids,
        &FeatureVisibility::all_enabled(),
    )
}

/// Advances `state` by one key input while respecting hidden [`FeatureVisibility`] groups.
pub fn resolve_keytip_step_for_visibility(
    state: &mut KeyTipState,
    key_input: &str,
    qat_slots: &[String],
    visible_tab_ids: &[&'static str],
    vis: &FeatureVisibility,
) -> KeyTipStepOutcome {
    if !state.active {
        return KeyTipStepOutcome::NoMatch;
    }
    if is_escape_key(key_input) {
        return if state.step_back() {
            KeyTipStepOutcome::SteppedBack
        } else {
            KeyTipStepOutcome::Exited
        };
    }
    let Some(ch) = normalize_keytip_char(key_input) else {
        return KeyTipStepOutcome::NoMatch;
    };
    let mut candidate = String::with_capacity(state.buffer.len() + 1);
    candidate.push_str(&state.buffer);
    candidate.push(ch);

    match state.layer {
        KeyTipLayer::TopBar => {
            resolve_top_bar_step(state, &candidate, qat_slots, visible_tab_ids, vis)
        }
        KeyTipLayer::TabCommands(tab_id) => {
            resolve_tab_commands_step(state, tab_id, &candidate, vis)
        }
    }
}

/// Renders one high-contrast KeyTip pill badge highlighting any matched prefix in `buffer`.
#[must_use]
pub fn render_keytip_badge(code: &str, buffer: &str, cx: &App) -> AnyElement {
    let matched_len = if !buffer.is_empty() && code.starts_with(buffer) {
        buffer.len().min(code.len())
    } else {
        0
    };
    let (typed, rest) = code.split_at(matched_len);
    let badge_bg = cx.theme().foreground;
    let badge_fg = cx.theme().background;
    let accent_fg = cx.theme().primary;

    h_flex()
        .flex_none()
        .items_center()
        .justify_center()
        .px_1()
        .py_0()
        .rounded_xs()
        .border_1()
        .border_color(cx.theme().border)
        .bg(badge_bg)
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .when(!typed.is_empty(), |el| {
            el.child(div().text_color(accent_fg).child(typed.to_owned()))
        })
        .child(div().text_color(badge_fg).child(rest.to_owned()))
        .into_any_element()
}

/// Wraps `child` with a positioned KeyTip badge overlay (never used in canvas, print, or PDF output).
#[must_use]
pub fn wrap_with_keytip_badge(child: AnyElement, code: &str, buffer: &str, cx: &App) -> AnyElement {
    div()
        .relative()
        .flex_none()
        .child(child)
        .child(
            div()
                .absolute()
                .bottom(px(-5.0))
                .right(px(-2.0))
                .child(render_keytip_badge(code, buffer, cx)),
        )
        .into_any_element()
}

/// Parses an `&`-annotated menu label into `(clean_display, Some((byte_index, UPPERCASE_CHAR)))`.
///
/// Escaped `&&` collapses to a literal `&`. The first single `&` followed by a non-whitespace
/// character designates the mnemonic byte offset in the returned display string.
#[must_use]
pub fn parse_mnemonic(label: &str) -> (String, Option<(usize, char)>) {
    let mut display = String::with_capacity(label.len());
    let mut mnemonic: Option<(usize, char)> = None;
    let mut chars = label.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch != '&' {
            display.push(ch);
            continue;
        }
        match chars.peek().copied() {
            Some('&') => {
                let _ = chars.next();
                display.push('&');
            }
            Some(next_ch) if !next_ch.is_whitespace() && mnemonic.is_none() => {
                let _ = chars.next();
                let byte_idx = display.len();
                display.push(next_ch);
                mnemonic = Some((byte_idx, next_ch.to_ascii_uppercase()));
            }
            _ => display.push('&'),
        }
    }
    (display, mnemonic)
}

/// Returns the deterministic Classic top-level mnemonic character for `menu_id`.
#[must_use]
pub fn classic_menu_mnemonic(menu_id: &str) -> Option<char> {
    CLASSIC_MENU_MNEMONICS
        .iter()
        .find(|(id, _)| *id == menu_id)
        .map(|(_, ch)| *ch)
}

/// Finds the visible Classic menu index matching mnemonic character `ch` (case-insensitive).
#[must_use]
pub fn classic_menu_index_for_mnemonic(menu_ids: &[&str], ch: char) -> Option<usize> {
    let target = ch.to_ascii_uppercase();
    if !target.is_ascii_alphabetic() {
        return None;
    }
    menu_ids
        .iter()
        .position(|id| classic_menu_mnemonic(id) == Some(target))
}

/// Resolves `(display_text, inline_underline, non_latin_suffix)` for a Classic menu label.
#[must_use]
pub fn resolve_classic_menu_label(
    menu_id: &str,
    localized_label: &str,
) -> (String, Option<(usize, usize)>, Option<char>) {
    let (clean, parsed) = parse_mnemonic(localized_label);
    if let Some((byte_idx, _)) = parsed
        && let Some(ch) = clean.get(byte_idx..).and_then(|s| s.chars().next())
    {
        return (clean, Some((byte_idx, byte_idx + ch.len_utf8())), None);
    }
    let Some(target) = classic_menu_mnemonic(menu_id) else {
        return (clean, None, None);
    };
    if let Some((byte_idx, ch)) = clean
        .char_indices()
        .find(|(_, c)| c.to_ascii_uppercase() == target)
    {
        return (clean, Some((byte_idx, byte_idx + ch.len_utf8())), None);
    }
    (clean, None, Some(target))
}

pub(super) fn plan_classic_mnemonic_render(
    menu_id: &str,
    localized_label: &str,
    show_mnemonics: bool,
) -> ClassicMnemonicRenderPlan {
    let (clean, inline_range, suffix_char) = resolve_classic_menu_label(menu_id, localized_label);
    if !show_mnemonics {
        return ClassicMnemonicRenderPlan::Plain(clean);
    }
    if let Some((start, end)) = inline_range {
        return ClassicMnemonicRenderPlan::Inline {
            prefix: clean.get(..start).unwrap_or("").to_owned(),
            mnemonic: clean.get(start..end).unwrap_or("").to_owned(),
            suffix: clean.get(end..).unwrap_or("").to_owned(),
            ltr_flex: true,
        };
    }
    if let Some(ch) = suffix_char {
        return ClassicMnemonicRenderPlan::SuffixBadge {
            clean,
            suffix_char: ch,
            outer_locale_dir: true,
            badge_ltr_flex: true,
        };
    }
    ClassicMnemonicRenderPlan::Plain(clean)
}

/// Computes the UTF-8 byte range of an inline mnemonic inside `format!("{prefix}{mnemonic}{suffix}")`.
#[must_use]
pub const fn inline_mnemonic_byte_range(prefix: &str, mnemonic: &str) -> std::ops::Range<usize> {
    prefix.len()..(prefix.len() + mnemonic.len())
}

pub(super) fn mnemonic_underline_style() -> HighlightStyle {
    HighlightStyle {
        underline: Some(UnderlineStyle {
            thickness: px(1.0),
            color: None,
            wavy: false,
        }),
        ..Default::default()
    }
}

/// Renders a Classic Menu Bar label, underlining its mnemonic letter only when `show_mnemonics` is true.
#[must_use]
pub fn render_classic_mnemonic_label(
    menu_id: &str,
    localized_label: &str,
    show_mnemonics: bool,
    cx: &App,
) -> AnyElement {
    match plan_classic_mnemonic_render(menu_id, localized_label, show_mnemonics) {
        ClassicMnemonicRenderPlan::Plain(clean) => {
            div().child(StyledText::new(clean)).into_any_element()
        }
        ClassicMnemonicRenderPlan::Inline {
            prefix,
            mnemonic,
            suffix,
            ..
        } => {
            let range = inline_mnemonic_byte_range(&prefix, &mnemonic);
            let clean = format!("{prefix}{mnemonic}{suffix}");
            let styled = if range.is_empty() {
                StyledText::new(clean)
            } else {
                StyledText::new(clean).with_highlights([(range, mnemonic_underline_style())])
            };
            div().child(styled).into_any_element()
        }
        ClassicMnemonicRenderPlan::SuffixBadge {
            clean, suffix_char, ..
        } => {
            let badge = format!("({suffix_char})");
            let range = 1..(1 + suffix_char.len_utf8());
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(StyledText::new(clean))
                .child(
                    StyledText::new(badge).with_highlights([(range, mnemonic_underline_style())]),
                )
                .into_any_element()
        }
    }
}

/// Returns `true` when `modifiers` represents Windows `AltGr` (`Control + Alt` without `Meta`).
#[must_use]
pub const fn is_windows_alt_gr_modifiers(modifiers: &Modifiers, platform: KeyPlatform) -> bool {
    matches!(platform, KeyPlatform::Windows)
        && modifiers.control
        && modifiers.alt
        && !modifiers.platform
}

/// Returns `true` if `key` names a standalone `Alt` / `Option` modifier key.
#[must_use]
pub fn is_standalone_alt_key(key: &str) -> bool {
    matches!(
        key.trim().to_ascii_lowercase().as_str(),
        "alt" | "option" | "lalt" | "ralt" | "altleft" | "altright"
    )
}

/// Cycles from `current` forward (`reverse == false`, `F6`) or backward (`reverse == true`,
/// `Shift+F6`) across available workspace landmarks, wrapping cleanly in both directions.
#[must_use]
pub fn cycle_workspace_region(
    current: WorkspaceFocusRegion,
    reverse: bool,
    availability: WorkspaceRegionAvailability,
) -> WorkspaceFocusRegion {
    let start = REGION_RING.iter().position(|&r| r == current).unwrap_or(2);
    let len = REGION_RING.len();
    for step in 1..=len {
        let idx = if reverse {
            (start + len - (step % len)) % len
        } else {
            (start + step) % len
        };
        let candidate = REGION_RING[idx];
        if availability.is_available(candidate) {
            return candidate;
        }
    }
    current
}

/// Returns the localized screen-reader landmark announcement string for `region`.
#[must_use]
pub fn workspace_landmark_announcement(locale: Locale, region: WorkspaceFocusRegion) -> String {
    let key = match region {
        WorkspaceFocusRegion::Chrome => "a11y.landmarkChrome",
        WorkspaceFocusRegion::LeftPane => "a11y.landmarkLeftPane",
        WorkspaceFocusRegion::Canvas => "a11y.landmarkCanvas",
        WorkspaceFocusRegion::RightPane => "a11y.landmarkRightPane",
        WorkspaceFocusRegion::StatusBar => "a11y.landmarkStatusBar",
    };
    catalog(locale).translate(key)
}
