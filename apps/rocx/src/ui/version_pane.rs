//! Local Version History side pane (`ActivePanel::VersionHistory`, `Task 5`).

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, ElementId, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Styled as _, Window, div, px,
};
use rocx_commands::EditorSession;
use rocx_contracts::CommandId;
use rocx_i18n::{Catalog, catalog};
use rocx_versioning::{VersionEntry, VersionKind};

use crate::state::ActivePanel;
use crate::ui::ribbon::{SidePaneLogicalDividerEdge, pane_header};
use crate::ui::slot_widgets::{CustomUiDispatcher, lucide_15_icon};
use crate::ui::theme::ChromeUiTokens;

const VERSION_AND_COMPARE_I18N_KEYS: &[&str] = &[
    "common.apply",
    "common.cancel",
    "common.close",
    "compare.compareHeadersFooters",
    "compare.compareNotes",
    "compare.compareTables",
    "compare.identicalDocuments",
    "compare.originalDocument",
    "compare.revisedDocument",
    "compare.runCompare",
    "compare.title",
    "compareDocuments.author",
    "compareDocuments.detectFormatting",
    "compareDocuments.errors.invalidOriginal",
    "compareDocuments.errors.invalidRevised",
    "compareDocuments.fileRequired",
    "disabledReason.noVersionHistory",
    "disabledReason.trackedOnly",
    "disabledReason.unavailable",
    "disabledReason.viewing",
    "toolbar.save",
    "versionHistory.autoSave",
    "versionHistory.compareWithCurrent",
    "versionHistory.delete",
    "versionHistory.empty",
    "versionHistory.labelInvalid",
    "versionHistory.labelPlaceholder",
    "versionHistory.namedVersion",
    "versionHistory.pin",
    "versionHistory.preRestore",
    "versionHistory.rename",
    "versionHistory.restoreAsCopy",
    "versionHistory.restoreIntoCurrent",
    "versionHistory.restoredNotice",
    "versionHistory.saveNamed",
    "versionHistory.title",
    "versionHistory.unpin",
];

/// Returns all `rocx-i18n` translation keys rendered by the Compare dialog,
/// Save Named Version dialog, and Version History side pane across all 14 locales.
#[must_use]
pub const fn all_version_and_compare_i18n_keys() -> &'static [&'static str] {
    VERSION_AND_COMPARE_I18N_KEYS
}

/// Callback targeting a single version snapshot identifier (`version_id`).
pub type VersionIdDispatcher = Rc<dyn Fn(String, &mut Window, &mut App)>;
/// Callback toggling the pinned flag (`(version_id, next_pinned)`).
pub type VersionPinDispatcher = Rc<dyn Fn(String, bool, &mut Window, &mut App)>;

/// Single local snapshot row projected inside [`VersionHistoryPaneModel`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionHistoryPaneItem {
    /// Snapshot identifier within the document manifest.
    pub version_id: String,
    /// Optional human-readable version label.
    pub label: Option<String>,
    /// Classification of how this version was recorded.
    pub kind: VersionKind,
    /// Translation key for the snapshot classification badge.
    pub kind_label_key: &'static str,
    /// Reviewer/author name associated with this snapshot.
    pub author: String,
    /// Unix epoch seconds timestamp when the snapshot was written.
    pub created_epoch_secs: i64,
    /// Formatted UTC timestamp string (`YYYY-MM-DD HH:MM UTC`).
    pub formatted_utc: String,
    /// Exact `.docx` blob byte size.
    pub byte_len: u64,
    /// Compact human-readable byte size (`B`, `KiB`, or `MiB`).
    pub formatted_size: String,
    /// Whether automatic FIFO eviction is blocked for this snapshot.
    pub pinned: bool,
}

impl VersionHistoryPaneItem {
    fn from_entry(entry: VersionEntry) -> Self {
        let kind_label_key = match entry.kind {
            VersionKind::AutoSave => "versionHistory.autoSave",
            VersionKind::Named => "versionHistory.namedVersion",
            VersionKind::PreRestore => "versionHistory.preRestore",
        };
        let formatted_utc = format_utc_timestamp(entry.created_epoch_secs);
        let formatted_size = format_compact_byte_size(entry.byte_len);
        Self {
            version_id: entry.version_id.to_string(),
            label: entry.label.map(|l| l.to_string()),
            kind: entry.kind,
            kind_label_key,
            author: entry.author.to_string(),
            created_epoch_secs: entry.created_epoch_secs,
            formatted_utc,
            byte_len: entry.byte_len,
            formatted_size,
            pinned: entry.pinned,
        }
    }
}

/// Cached view model backing the Local Version History side pane (`R5`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionHistoryPaneModel {
    /// Snapshot entries sorted newest first by creation timestamp.
    pub items: Vec<VersionHistoryPaneItem>,
    /// Whether a local [`rocx_versioning::VersionStore`] is configured for this session.
    pub has_version_store: bool,
    /// Whether `version.saveNamed` is currently enabled.
    pub can_save_named: bool,
    /// Whether `version.restoreIntoCurrent` is currently permitted (not read-only or tracked-only).
    pub can_restore_into_current: bool,
    /// Optional localized reason key explaining why version actions or restore are disabled.
    pub disabled_reason_key: Option<&'static str>,
    /// Optional localized explanation explaining why version actions or restore are disabled.
    pub disabled_reason: Option<String>,
}

impl VersionHistoryPaneModel {
    /// Projects the local Version History state from `session`.
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let cat = catalog(session.locale());
        let Some(store) = session.version_store() else {
            return Self {
                items: Vec::new(),
                has_version_store: false,
                can_save_named: false,
                can_restore_into_current: false,
                disabled_reason_key: Some("disabledReason.noVersionHistory"),
                disabled_reason: Some(cat.translate("disabledReason.noVersionHistory")),
            };
        };

        let items = session
            .version_doc_key()
            .ok()
            .and_then(|key| store.list_versions(&key).ok())
            .unwrap_or_default()
            .into_iter()
            .map(VersionHistoryPaneItem::from_entry)
            .collect();

        let (can_save_named, save_reason) = check_can_execute(session, "version.saveNamed");
        let (can_restore_into_current, restore_reason) =
            check_can_execute(session, "version.restoreIntoCurrent");
        let disabled_reason_key = if !can_restore_into_current {
            restore_reason
        } else if !can_save_named {
            save_reason
        } else {
            None
        };
        let disabled_reason = disabled_reason_key.map(|k| cat.translate(k));

        Self {
            items,
            has_version_store: true,
            can_save_named,
            can_restore_into_current,
            disabled_reason_key,
            disabled_reason,
        }
    }
}

/// Interactive callbacks and visual inputs passed to [`render_version_history_pane`].
pub struct VersionHistoryPaneProps<'a> {
    /// Cached Version History view model for the active document.
    pub model: &'a VersionHistoryPaneModel,
    /// Localization catalog matching the session locale.
    pub catalog: &'a Catalog,
    /// Theme tokens shared across desktop chrome panes.
    pub tokens: ChromeUiTokens,
    /// Snapshot ID currently open for inline rename, if any.
    pub renaming_version_id: Option<&'a str>,
    /// Inline rename input entity shown on the active snapshot card.
    pub rename_input: Option<&'a Entity<InputState>>,
    /// Transient localized status banner (for example `versionHistory.restoredNotice`).
    pub status_notice: Option<&'a str>,
    /// Opens the Save Named Version modal dialog.
    pub on_save_named: CustomUiDispatcher,
    /// Enters inline rename mode for a snapshot ID.
    pub on_start_rename: VersionIdDispatcher,
    /// Submits the active inline rename edit for a snapshot ID.
    pub on_submit_rename: VersionIdDispatcher,
    /// Cancels inline rename mode.
    pub on_cancel_rename: CustomUiDispatcher,
    /// Pins or unpins a snapshot ID.
    pub on_toggle_pin: VersionPinDispatcher,
    /// Compares a snapshot against the current document in an untitled redline window.
    pub on_compare_with_current: VersionIdDispatcher,
    /// Opens a snapshot as an untitled copy window (`source_path: None`).
    pub on_restore_as_copy: VersionIdDispatcher,
    /// Replaces the current document with a snapshot after recording a `PreRestore` snapshot.
    pub on_restore_into_current: VersionIdDispatcher,
    /// Deletes a snapshot from the local profile version store.
    pub on_delete: VersionIdDispatcher,
    /// Closes the Version History side pane.
    pub on_close: CustomUiDispatcher,
}

/// Renders the body contents of the Local Version History side pane without outer dock chrome.
#[must_use]
pub(crate) fn render_version_history_pane_body(
    props: &VersionHistoryPaneProps<'_>,
    cx: &App,
) -> AnyElement {
    let mut body = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(render_top_toolbar(props));

    if let Some(notice) = props.status_notice {
        body = body.child(render_notice_banner(notice, false, props.tokens, cx));
    }
    if let Some(reason) = props.model.disabled_reason.as_ref() {
        body = body.child(render_notice_banner(reason, true, props.tokens, cx));
    }

    body.child(render_snapshot_list(props, cx))
        .into_any_element()
}

/// Renders the collapsible Local Version History side pane (`ActivePanel::VersionHistory`).
#[must_use]
pub fn render_version_history_pane(props: &VersionHistoryPaneProps<'_>, cx: &App) -> AnyElement {
    let cat = props.catalog;
    let pane = v_flex()
        .id("rocx-version-history-pane")
        .flex_none()
        .w(px(280.0))
        .h_full();
    let header_title = cat.translate("versionHistory.title");
    let close_tip = cat.translate("common.close");
    let body = render_version_history_pane_body(props, cx);

    let border_edge = SidePaneLogicalDividerEdge::for_panel(ActivePanel::VersionHistory)
        .unwrap_or(SidePaneLogicalDividerEdge::Start);
    border_edge
        .apply_border(pane, cx)
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.pane_bg)
        .child(pane_header(
            header_title,
            close_tip,
            props.tokens,
            Rc::clone(&props.on_close),
            cx,
        ))
        .child(body)
        .into_any_element()
}

fn render_top_toolbar(props: &VersionHistoryPaneProps<'_>) -> AnyElement {
    let on_save = Rc::clone(&props.on_save_named);
    div()
        .w_full()
        .px(px(10.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(
            Button::new("version-save-named-btn")
                .small()
                .primary()
                .w_full()
                .icon(lucide_15_icon(IconName::SavePlus))
                .label(props.catalog.translate("versionHistory.saveNamed"))
                .disabled(!props.model.can_save_named)
                .on_click(move |_, window, app| on_save(window, app)),
        )
        .into_any_element()
}

fn render_notice_banner(
    text: &str,
    is_muted: bool,
    tokens: ChromeUiTokens,
    cx: &App,
) -> AnyElement {
    let fg = if is_muted {
        cx.theme().muted_foreground
    } else {
        cx.theme().foreground
    };
    div()
        .w_full()
        .px(px(10.0))
        .py(px(6.0))
        .border_b_1()
        .border_color(tokens.ribbon_border)
        .bg(cx.theme().secondary)
        .text_xs()
        .text_color(fg)
        .child(text.to_owned())
        .into_any_element()
}

fn render_snapshot_list(props: &VersionHistoryPaneProps<'_>, cx: &App) -> AnyElement {
    if props.model.items.is_empty() {
        return div()
            .flex_1()
            .min_h_0()
            .w_full()
            .p(px(12.0))
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(props.catalog.translate("versionHistory.empty"))
            .into_any_element();
    }

    let mut list = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .p(px(8.0))
        .gap_2()
        .overflow_y_scrollbar();

    for (idx, item) in props.model.items.iter().enumerate() {
        list = list.child(render_snapshot_card(idx, item, props, cx));
    }
    list.into_any_element()
}

fn render_snapshot_card(
    idx: usize,
    item: &VersionHistoryPaneItem,
    props: &VersionHistoryPaneProps<'_>,
    cx: &App,
) -> AnyElement {
    let cat = props.catalog;
    let kind_label = cat.translate(item.kind_label_key);
    let heading: SharedString = item
        .label
        .as_deref()
        .map(str::to_owned)
        .unwrap_or_else(|| kind_label.clone())
        .into();

    let mut card = v_flex()
        .w_full()
        .p(px(8.0))
        .gap_1()
        .rounded(px(6.0))
        .border_1()
        .border_color(props.tokens.ribbon_border)
        .bg(cx.theme().background);

    card = card.child(render_card_title_row(idx, heading, &kind_label, item, cx));
    card = card.child(render_card_meta_row(item, cx));

    if props.renaming_version_id == Some(item.version_id.as_str())
        && let Some(input) = props.rename_input
    {
        card = card.child(render_inline_rename_row(idx, item, input, props, cx));
    } else {
        card = card.child(render_card_actions(idx, item, props, cx));
    }

    card.into_any_element()
}

/// Returns the per-card GPUI [`ElementId`] for a snapshot card's pinned indicator badge.
#[must_use]
pub fn pinned_badge_element_id(idx: usize) -> ElementId {
    ("ver-pinned-badge", idx).into()
}

fn render_card_title_row(
    idx: usize,
    heading: SharedString,
    kind_label: &str,
    item: &VersionHistoryPaneItem,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_1()
        .w_full()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(heading),
        )
        .child(
            div()
                .flex_none()
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(cx.theme().secondary)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(kind_label.to_owned()),
        );
    if item.pinned {
        row = row.child(
            Button::new(pinned_badge_element_id(idx))
                .xsmall()
                .ghost()
                .icon(lucide_15_icon(IconName::Pin))
                .disabled(true),
        );
    }
    row.into_any_element()
}

fn render_card_meta_row(item: &VersionHistoryPaneItem, cx: &App) -> AnyElement {
    let meta = format!(
        "{} · {} · {}",
        item.formatted_utc, item.formatted_size, item.author
    );
    div()
        .w_full()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(meta)
        .into_any_element()
}

fn render_inline_rename_row(
    idx: usize,
    item: &VersionHistoryPaneItem,
    input: &Entity<InputState>,
    props: &VersionHistoryPaneProps<'_>,
    cx: &App,
) -> AnyElement {
    let id = item.version_id.clone();
    let on_submit = Rc::clone(&props.on_submit_rename);
    let on_cancel = Rc::clone(&props.on_cancel_rename);
    v_flex()
        .w_full()
        .gap_1()
        .pt_1()
        .child(Input::new(input).small().w_full())
        .child(
            h_flex()
                .flex_row_dir(cx)
                .justify_flex_end()
                .gap_1()
                .child(
                    Button::new(("ver-ren-cancel", idx))
                        .xsmall()
                        .outline()
                        .label(props.catalog.translate("common.cancel"))
                        .on_click(move |_, window, app| on_cancel(window, app)),
                )
                .child(
                    Button::new(("ver-ren-apply", idx))
                        .xsmall()
                        .primary()
                        .label(props.catalog.translate("common.apply"))
                        .on_click(move |_, window, app| on_submit(id.clone(), window, app)),
                ),
        )
        .into_any_element()
}

fn render_card_actions(
    idx: usize,
    item: &VersionHistoryPaneItem,
    props: &VersionHistoryPaneProps<'_>,
    cx: &App,
) -> AnyElement {
    let cat = props.catalog;
    let id_ren = item.version_id.clone();
    let id_pin = item.version_id.clone();
    let id_cmp = item.version_id.clone();
    let id_copy = item.version_id.clone();
    let id_restore = item.version_id.clone();
    let id_del = item.version_id.clone();

    let next_pinned = !item.pinned;
    let (pin_label, pin_icon) = if item.pinned {
        (cat.translate("versionHistory.unpin"), IconName::PinOff)
    } else {
        (cat.translate("versionHistory.pin"), IconName::Pin)
    };

    let on_ren = Rc::clone(&props.on_start_rename);
    let on_pin = Rc::clone(&props.on_toggle_pin);
    let on_cmp = Rc::clone(&props.on_compare_with_current);
    let on_copy = Rc::clone(&props.on_restore_as_copy);
    let on_restore = Rc::clone(&props.on_restore_into_current);
    let on_del = Rc::clone(&props.on_delete);

    v_flex()
        .w_full()
        .gap_1()
        .pt_1()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_1()
                .child(
                    Button::new(("ver-cmp", idx))
                        .xsmall()
                        .outline()
                        .icon(lucide_15_icon(IconName::GitCompareArrows))
                        .label(cat.translate("versionHistory.compareWithCurrent"))
                        .on_click(move |_, window, app| on_cmp(id_cmp.clone(), window, app)),
                )
                .child(
                    Button::new(("ver-copy", idx))
                        .xsmall()
                        .outline()
                        .icon(lucide_15_icon(IconName::Copy))
                        .label(cat.translate("versionHistory.restoreAsCopy"))
                        .on_click(move |_, window, app| on_copy(id_copy.clone(), window, app)),
                )
                .child(
                    Button::new(("ver-restore", idx))
                        .xsmall()
                        .outline()
                        .icon(lucide_15_icon(IconName::RotateCcw))
                        .label(cat.translate("versionHistory.restoreIntoCurrent"))
                        .disabled(!props.model.can_restore_into_current)
                        .on_click(move |_, window, app| {
                            on_restore(id_restore.clone(), window, app);
                        }),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_1()
                .child(
                    Button::new(("ver-rename", idx))
                        .xsmall()
                        .ghost()
                        .icon(lucide_15_icon(IconName::Pencil))
                        .label(cat.translate("versionHistory.rename"))
                        .on_click(move |_, window, app| on_ren(id_ren.clone(), window, app)),
                )
                .child(
                    Button::new(("ver-pin", idx))
                        .xsmall()
                        .ghost()
                        .icon(lucide_15_icon(pin_icon))
                        .label(pin_label)
                        .on_click(move |_, window, app| {
                            on_pin(id_pin.clone(), next_pinned, window, app);
                        }),
                )
                .child(
                    Button::new(("ver-del", idx))
                        .xsmall()
                        .ghost()
                        .icon(lucide_15_icon(IconName::Trash))
                        .label(cat.translate("versionHistory.delete"))
                        .on_click(move |_, window, app| on_del(id_del.clone(), window, app)),
                ),
        )
        .into_any_element()
}

fn check_can_execute(session: &EditorSession, id: &'static str) -> (bool, Option<&'static str>) {
    let Ok(cmd_id) = CommandId::new(id) else {
        return (false, Some("disabledReason.unavailable"));
    };
    let st = session.can_execute(&cmd_id);
    (st.enabled, st.reason_key)
}

/// Formats a Unix epoch second timestamp into `YYYY-MM-DD HH:MM UTC` without external crates.
#[must_use]
pub fn format_utc_timestamp(epoch_secs: i64) -> String {
    let days = epoch_secs.div_euclid(86_400);
    let secs_in_day = epoch_secs.rem_euclid(86_400);
    let hour = secs_in_day / 3_600;
    let minute = (secs_in_day % 3_600) / 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

// Howard Hinnant's proleptic Gregorian civil-from-days conversion.
fn civil_from_days(z_in: i64) -> (i64, u32, u32) {
    let z = z_in + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

/// Formats a byte count into a compact binary unit (`B`, `KiB`, or `MiB`).
#[must_use]
pub fn format_compact_byte_size(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    if bytes < KIB {
        format!("{bytes} B")
    } else if bytes < MIB {
        format!("{:.1} KiB", bytes as f64 / KIB as f64)
    } else {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_commands::{CommandRequest, EditorSession, PathSandbox, SessionConfig};
    use rocx_contracts::{AuthorIdentity, CommandId, ResourceLimits};
    use rocx_store::{OoxmlAttribute, OoxmlElement, OoxmlPackage, PrefixTag, XmlNamespace};
    use rocx_versioning::{VersionKind, VersionStore, VersionStoreConfig};
    use serde_json::json;

    use super::{
        VersionHistoryPaneItem, VersionHistoryPaneModel, all_version_and_compare_i18n_keys,
        format_compact_byte_size, format_utc_timestamp, pinned_badge_element_id,
    };

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("rocx-vp-{prefix}-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn cmd(name: &str, params: serde_json::Value) -> CommandRequest {
        CommandRequest::new(CommandId::new(name).expect("valid command"), params)
    }

    fn with_protection(session: &EditorSession, edit_mode: &str) -> EditorSession {
        let mut pkg = session.package().clone();
        rocx_store::ensure_settings_part(&mut pkg).expect("settings part");
        let prot = OoxmlElement {
            id: rocx_contracts::NodeId(0),
            kind: rocx_store::NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("documentProtection"),
            meta: None,
            attributes: Box::new([
                OoxmlAttribute::new(
                    XmlNamespace::Wml,
                    Arc::from("edit"),
                    Some(Arc::from("w")),
                    edit_mode,
                ),
                OoxmlAttribute::new(
                    XmlNamespace::Wml,
                    Arc::from("enforcement"),
                    Some(Arc::from("w")),
                    "1",
                ),
            ]),
            children: Box::new([]),
        };
        rocx_store::upsert_settings_element(&mut pkg, "documentProtection", Some(prot))
            .expect("upsert protection");
        let bytes = pkg.to_bytes().expect("serialize");
        let (reloaded, _) =
            OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload");
        EditorSession::from_package(
            reloaded,
            session.lifecycle().source_path.clone(),
            SessionConfig {
                version_store: session.version_store().cloned(),
                author: session.author().clone(),
                ..SessionConfig::default()
            },
        )
        .expect("protected session")
    }

    fn body_plain_text(session: &EditorSession) -> String {
        let mut out = String::new();
        for &pid in session.store().body().index().paragraphs() {
            if let Some(el) =
                rocx_store::ops::find_element_in_part(session.package().main_part(), pid)
            {
                out.push_str(&session.project_paragraph_text(el));
            }
        }
        out
    }

    #[test]
    fn version_history_pane_model_and_actions_cover_lifecycle_and_reversible_restore() {
        assert!(!all_version_and_compare_i18n_keys().is_empty());
        assert_eq!(format_utc_timestamp(0), "1970-01-01 00:00 UTC");
        assert_eq!(format_utc_timestamp(1_795_348_800), "2026-11-22 12:00 UTC");
        assert_eq!(format_compact_byte_size(512), "512 B");
        assert_eq!(format_compact_byte_size(1_536), "1.5 KiB");
        assert_eq!(format_compact_byte_size(2 * 1024 * 1024), "2.0 MiB");

        assert_no_store_pane_model();

        let tmp = TempDirGuard::new("lifecycle");
        let doc_dir = tmp.path().join("docs");
        fs::create_dir_all(&doc_dir).expect("docs dir");
        let vstore = Arc::new(
            VersionStore::new(VersionStoreConfig::with_versions_root(
                tmp.path().join("versions"),
            ))
            .expect("vstore"),
        );
        let mut session = EditorSession::new_blank(SessionConfig {
            sandbox: PathSandbox::confined(vec![doc_dir.clone()], vec![doc_dir.clone()]),
            version_store: Some(Arc::clone(&vstore)),
            author: AuthorIdentity::new("Alice", None).expect("author"),
            ..SessionConfig::default()
        })
        .expect("session");

        let named_id = assert_save_rename_pin_and_compare(&mut session, &doc_dir);
        assert_restore_delete_and_protection(&mut session, &named_id);
    }

    fn assert_no_store_pane_model() {
        let no_store_session =
            EditorSession::new_blank(SessionConfig::default()).expect("no-store session");
        let no_store_model = VersionHistoryPaneModel::from_session(&no_store_session);
        assert!(!no_store_model.has_version_store);
        assert!(!no_store_model.can_save_named);
        assert!(no_store_model.items.is_empty());
        assert!(no_store_model.disabled_reason.is_some());
    }

    fn assert_save_rename_pin_and_compare(session: &mut EditorSession, doc_dir: &Path) -> String {
        let active_path = doc_dir.join("active.docx");
        session
            .execute_command(cmd("edit.insertText", json!({ "text": "Version one" })))
            .expect("insert v1");
        session
            .execute_command(cmd(
                "file.saveAs",
                json!({ "path": active_path.to_string_lossy() }),
            ))
            .expect("saveAs auto-save");

        let named_out = session
            .execute_command(cmd("version.saveNamed", json!({ "label": "Milestone 1" })))
            .expect("saveNamed");
        let named_id = named_out.data["version"]["versionId"]
            .as_str()
            .expect("versionId")
            .to_owned();

        session
            .execute_command(cmd("edit.insertText", json!({ "text": " latest" })))
            .expect("insert latest");

        let model = VersionHistoryPaneModel::from_session(session);
        assert!(model.has_version_store);
        assert!(model.can_save_named);
        assert!(model.can_restore_into_current);
        assert_eq!(model.items.len(), 2);
        let named_item = model
            .items
            .iter()
            .find(|i| i.version_id == named_id)
            .expect("named item present");
        assert_eq!(named_item.kind, VersionKind::Named);
        assert_eq!(named_item.kind_label_key, "versionHistory.namedVersion");
        assert!(named_item.pinned);
        assert!(named_item.formatted_utc.ends_with(" UTC"));
        assert!(!named_item.formatted_size.is_empty());

        session
            .execute_command(cmd(
                "version.rename",
                json!({ "versionId": named_id, "label": "Renamed 1" }),
            ))
            .expect("rename");
        session
            .execute_command(cmd(
                "version.setPinned",
                json!({ "versionId": named_id, "pinned": false }),
            ))
            .expect("unpin");
        let after_rename = VersionHistoryPaneModel::from_session(session);
        let renamed_item = after_rename
            .items
            .iter()
            .find(|i| i.version_id == named_id)
            .expect("renamed item");
        assert_eq!(renamed_item.label.as_deref(), Some("Renamed 1"));
        assert!(!renamed_item.pinned);

        session
            .execute_command(cmd(
                "version.compareWithCurrent",
                json!({ "versionId": named_id }),
            ))
            .expect("compareWithCurrent");
        assert!(session.take_pending_compare_package().is_some());
        named_id
    }

    fn assert_restore_delete_and_protection(session: &mut EditorSession, named_id: &str) {
        session
            .execute_command(cmd(
                "version.restoreAsCopy",
                json!({ "versionId": named_id }),
            ))
            .expect("restoreAsCopy");
        assert!(session.take_pending_compare_package().is_some());
        assert_eq!(body_plain_text(session), "Version one latest");

        let restored = session
            .execute_command(cmd(
                "version.restoreIntoCurrent",
                json!({ "versionId": named_id }),
            ))
            .expect("restoreIntoCurrent");
        let safety_id = restored.data["safetySnapshot"]["versionId"]
            .as_str()
            .expect("safety id")
            .to_owned();
        assert_eq!(restored.data["safetySnapshot"]["kind"], "preRestore");
        assert_eq!(body_plain_text(session), "Version one");

        let after_restore = VersionHistoryPaneModel::from_session(session);
        assert_eq!(after_restore.items.len(), 3);
        let safety_item = after_restore
            .items
            .iter()
            .find(|i| i.version_id == safety_id)
            .expect("safety item");
        assert_eq!(safety_item.kind, VersionKind::PreRestore);
        assert_eq!(safety_item.kind_label_key, "versionHistory.preRestore");

        session
            .execute_command(cmd(
                "version.restoreIntoCurrent",
                json!({ "versionId": safety_id }),
            ))
            .expect("restore safety back");
        assert_eq!(body_plain_text(session), "Version one latest");

        session
            .execute_command(cmd("version.delete", json!({ "versionId": named_id })))
            .expect("delete renamed");
        let after_delete = VersionHistoryPaneModel::from_session(session);
        assert!(!after_delete.items.iter().any(|i| i.version_id == named_id));

        let read_only = with_protection(session, "readOnly");
        let ro_model = VersionHistoryPaneModel::from_session(&read_only);
        assert!(!ro_model.can_restore_into_current);
        assert!(ro_model.disabled_reason.is_some());

        let tracked_only = with_protection(session, "trackedChanges");
        let tc_model = VersionHistoryPaneModel::from_session(&tracked_only);
        assert!(!tc_model.can_restore_into_current);
        assert!(tc_model.disabled_reason.is_some());
    }

    #[test]
    fn pinned_badge_element_ids_are_distinct_within_same_second() {
        let same_epoch = 1_795_348_800_i64;
        let item_a = VersionHistoryPaneItem {
            version_id: "v1".to_owned(),
            label: Some("First".to_owned()),
            kind: VersionKind::Named,
            kind_label_key: "versionHistory.namedVersion",
            author: "Alice".to_owned(),
            created_epoch_secs: same_epoch,
            formatted_utc: format_utc_timestamp(same_epoch),
            byte_len: 1024,
            formatted_size: format_compact_byte_size(1024),
            pinned: true,
        };
        let item_b = VersionHistoryPaneItem {
            version_id: "v2".to_owned(),
            label: Some("Second".to_owned()),
            created_epoch_secs: same_epoch,
            ..item_a.clone()
        };
        assert_eq!(item_a.created_epoch_secs, item_b.created_epoch_secs);
        assert!(item_a.pinned && item_b.pinned);

        let id_a = pinned_badge_element_id(0);
        let id_b = pinned_badge_element_id(1);
        assert_ne!(id_a, id_b);
    }

    #[test]
    fn timestamp_and_compact_size_formatting_cover_boundaries() {
        assert_eq!(format_utc_timestamp(0), "1970-01-01 00:00 UTC");
        assert_eq!(format_utc_timestamp(-86_400), "1969-12-31 00:00 UTC");
        assert_eq!(format_utc_timestamp(1_582_934_400), "2020-02-29 00:00 UTC");

        assert_eq!(format_compact_byte_size(0), "0 B");
        assert_eq!(format_compact_byte_size(1023), "1023 B");
        assert_eq!(format_compact_byte_size(1024), "1.0 KiB");
        assert_eq!(format_compact_byte_size(1024 * 1024), "1.0 MiB");
    }
}
