#![forbid(unsafe_code)]

//! Generic edition-supplied right/left side panel renderer and command dispatcher.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, FontWeight, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};

use crate::launcher::{
    EditionActionContext, EditionActionResultItem, EditionFieldDragPayload,
    EditionSidePanelDescriptor, EditionSidePanelDragItem, EditionSidePanelEffect,
    EditionSidePanelListItem, EditionSidePanelSection, EditionSidePanelSectionKind,
    EditionSidePanelToolbarItem,
};
use crate::state::ActivePanel;
use crate::ui::AppWorkspaceView;
use crate::ui::slot_widgets::lucide_15_icon;

/// Callback invoking a toolbar, row, or field-insert command on the active edition side panel.
pub type EditionSidePanelCallback =
    Rc<dyn Fn(String, String, BTreeMap<String, String>, &mut Window, &mut App)>;

/// Props passed to [`render_edition_side_pane_body`].
pub struct EditionSidePaneProps<'a> {
    pub descriptor: Option<&'a EditionSidePanelDescriptor>,
    pub on_command: EditionSidePanelCallback,
}

fn resolve_icon(key: &str) -> IconName {
    match key {
        "database" => IconName::Database,
        "code" | "braces" | "condition" => IconName::Braces,
        "tag" | "field" | "plus" => IconName::Plus,
        "file-plus" | "link" => IconName::FilePlus,
        "eye" | "preview" | "search" => IconName::Eye,
        "play" | "run" => IconName::Play,
        "settings" | "edit" | "pencil" => IconName::Settings,
        "trash" | "remove" => IconName::Trash,
        "arrow-up" | "up" => IconName::ChevronUp,
        "arrow-down" | "down" => IconName::ChevronDown,
        "folder" => IconName::FolderOpen,
        _ => IconName::FileText,
    }
}

fn render_toolbar(
    panel_id: &str,
    items: &[EditionSidePanelToolbarItem],
    on_command: &EditionSidePanelCallback,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex()
        .w_full()
        .flex_wrap()
        .gap_1()
        .px_2()
        .py_1p5()
        .border_b_1()
        .border_color(cx.theme().border);
    for item in items {
        let cb = Rc::clone(on_command);
        let pid = panel_id.to_owned();
        let cid = item.id.clone();
        let tooltip = item.tooltip.clone();
        let btn = Button::new(SharedString::from(format!("ed-sp-tb-{}", item.id)))
            .icon(lucide_15_icon(resolve_icon(&item.icon)))
            .small()
            .outline()
            .tooltip(tooltip)
            .on_click(move |_, win, app| {
                cb(pid.clone(), cid.clone(), BTreeMap::new(), win, app);
            });
        row = row.child(btn);
    }
    row.into_any_element()
}

fn render_drag_item(
    panel_id: &str,
    item: &EditionSidePanelDragItem,
    on_command: &EditionSidePanelCallback,
    cx: &App,
) -> AnyElement {
    let payload = EditionFieldDragPayload {
        insert_text: item.insert_text.clone(),
        display_label: item.label.clone(),
    };
    let preview_label = item.label.clone();
    let cb = Rc::clone(on_command);
    let pid = panel_id.to_owned();
    let insert_text = item.insert_text.clone();
    let row = h_flex()
        .id(SharedString::from(format!("ed-sp-drag-{}", item.id)))
        .w_full()
        .items_center()
        .justify_between()
        .gap_1()
        .px_2()
        .py_1()
        .rounded(px(4.0))
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .hover(|s| s.bg(cx.theme().muted.opacity(0.6)))
        .cursor_grab()
        .on_drag(payload, move |_p, _pos, _window, cx| {
            let label = preview_label.clone();
            cx.new(|_| DragChipPreview(label))
        })
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(item.label.clone()),
                )
                .when(!item.detail.is_empty(), |col| {
                    col.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(item.detail.clone()),
                    )
                }),
        )
        .when_some(item.badge.clone(), |r, badge| {
            r.child(
                div()
                    .px_1()
                    .rounded(px(3.0))
                    .bg(cx.theme().muted)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(badge),
            )
        })
        .child(
            Button::new(SharedString::from(format!("ed-sp-ins-{}", item.id)))
                .icon(lucide_15_icon(IconName::Plus))
                .xsmall()
                .ghost()
                .on_click(move |_, win, app| {
                    let mut vals = BTreeMap::new();
                    vals.insert("insert_text".to_owned(), insert_text.clone());
                    cb(pid.clone(), "insert_drag_field".to_owned(), vals, win, app);
                }),
        );
    row.into_any_element()
}

struct DragChipPreview(String);

impl gpui_kit::Render for DragChipPreview {
    fn render(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(px(4.0))
            .border_1()
            .border_color(cx.theme().accent)
            .bg(cx.theme().background)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .child(self.0.clone())
    }
}

fn render_action_item(
    panel_id: &str,
    section_id: &str,
    item: &EditionSidePanelListItem,
    on_command: &EditionSidePanelCallback,
    cx: &App,
) -> AnyElement {
    let mut actions_row = h_flex().gap_0p5().flex_wrap();
    for act in &item.actions {
        let cb = Rc::clone(on_command);
        let pid = panel_id.to_owned();
        let cid = act.id.clone();
        let item_id = item.id.clone();
        let sec_id = section_id.to_owned();
        let mut btn = Button::new(SharedString::from(format!(
            "ed-sp-act-{}-{}-{}",
            section_id, item.id, act.id
        )))
        .xsmall();
        if act.primary {
            btn = btn.primary();
        } else {
            btn = btn.ghost();
        }
        if let Some(icon_key) = &act.icon {
            btn = btn.icon(lucide_15_icon(resolve_icon(icon_key)));
        }
        if !act.label.is_empty() {
            btn = btn.label(act.label.clone());
        }
        let btn = btn.on_click(move |_, win, app| {
            let mut vals = BTreeMap::new();
            vals.insert("item_id".to_owned(), item_id.clone());
            vals.insert("section_id".to_owned(), sec_id.clone());
            cb(pid.clone(), cid.clone(), vals, win, app);
        });
        actions_row = actions_row.child(btn);
    }

    let badge_color = match item.tone.as_deref() {
        Some("warning") => cx.theme().warning,
        Some("error") => cx.theme().danger,
        Some("info") => cx.theme().accent,
        _ => cx.theme().muted_foreground,
    };

    v_flex()
        .w_full()
        .gap_0p5()
        .px_2()
        .py_1p5()
        .rounded(px(4.0))
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(item.title.clone()),
                )
                .when_some(item.badge.clone(), |r, badge| {
                    r.child(
                        div()
                            .px_1()
                            .rounded(px(3.0))
                            .border_1()
                            .border_color(badge_color.opacity(0.5))
                            .text_xs()
                            .text_color(badge_color)
                            .child(badge),
                    )
                }),
        )
        .when(!item.subtitle.is_empty(), |col| {
            col.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(item.subtitle.clone()),
            )
        })
        .when(!item.actions.is_empty(), |col| col.child(actions_row))
        .into_any_element()
}

fn render_diagnostic_row(item: &EditionActionResultItem, cx: &App) -> AnyElement {
    let tone_color = match item.tone.as_str() {
        "error" => cx.theme().danger,
        "warning" => cx.theme().warning,
        "info" => cx.theme().accent,
        _ => cx.theme().muted_foreground,
    };
    v_flex()
        .w_full()
        .gap_0p5()
        .px_2()
        .py_1()
        .rounded(px(4.0))
        .border_1()
        .border_color(tone_color.opacity(0.4))
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(tone_color)
                        .child(item.badge.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .child(item.title.clone()),
                ),
        )
        .when(!item.message.is_empty(), |col| {
            col.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(item.message.clone()),
            )
        })
        .into_any_element()
}

fn render_section(
    panel_id: &str,
    section: &EditionSidePanelSection,
    on_command: &EditionSidePanelCallback,
    cx: &App,
) -> AnyElement {
    let mut col = v_flex().w_full().gap_1().px_2().py_1p5().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().foreground)
            .child(section.title.clone()),
    );
    match &section.kind {
        EditionSidePanelSectionKind::Summary { lines } => {
            for line in lines {
                col = col.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(line.clone()),
                );
            }
        }
        EditionSidePanelSectionKind::DraggableList { items, empty_hint } => {
            if items.is_empty() {
                col = col.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(empty_hint.clone()),
                );
            } else {
                for item in items {
                    col = col.child(render_drag_item(panel_id, item, on_command, cx));
                }
            }
        }
        EditionSidePanelSectionKind::ActionList { items, empty_hint } => {
            if items.is_empty() {
                col = col.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(empty_hint.clone()),
                );
            } else {
                for item in items {
                    col = col.child(render_action_item(
                        panel_id,
                        &section.id,
                        item,
                        on_command,
                        cx,
                    ));
                }
            }
        }
        EditionSidePanelSectionKind::Diagnostics {
            status,
            warnings,
            errors,
            items,
        } => {
            if let Some(msg) = status {
                col = col.child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().accent)
                        .child(msg.clone()),
                );
            }
            for err in errors {
                col = col.child(
                    div()
                        .px_1p5()
                        .py_1()
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(cx.theme().danger.opacity(0.5))
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(err.clone()),
                );
            }
            for warn in warnings {
                col = col.child(
                    div()
                        .px_1p5()
                        .py_1()
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(cx.theme().warning.opacity(0.5))
                        .text_xs()
                        .text_color(cx.theme().warning)
                        .child(warn.clone()),
                );
            }
            for item in items {
                col = col.child(render_diagnostic_row(item, cx));
            }
        }
    }
    col.border_b_1()
        .border_color(cx.theme().border.opacity(0.6))
        .into_any_element()
}

/// Renders the scrollable body of [`ActivePanel::EditionSidePanel`].
pub fn render_edition_side_pane_body(props: &EditionSidePaneProps<'_>, cx: &App) -> AnyElement {
    let Some(desc) = props.descriptor else {
        return v_flex()
            .flex_1()
            .w_full()
            .p_3()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("No edition panel available for this document."),
            )
            .into_any_element();
    };
    let mut sections_col = v_flex().w_full().pb_4();
    for section in &desc.sections {
        sections_col = sections_col.child(render_section(&desc.id, section, &props.on_command, cx));
    }
    v_flex()
        .flex_1()
        .w_full()
        .min_h_0()
        .child(render_toolbar(
            &desc.id,
            &desc.toolbar,
            &props.on_command,
            cx,
        ))
        .child(
            div()
                .flex_1()
                .w_full()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(sections_col),
        )
        .into_any_element()
}

impl AppWorkspaceView {
    /// Opens the edition side panel in the right dock.
    pub(crate) fn open_edition_side_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_backstage(window, cx);
        self.state.set_active_panel(ActivePanel::EditionSidePanel);
        cx.notify();
    }

    /// Executes a command originating from [`ActivePanel::EditionSidePanel`].
    pub(crate) fn run_edition_side_panel_command(
        &mut self,
        panel_id: &str,
        cmd_id: &str,
        values: BTreeMap<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if cmd_id == "insert_drag_field" {
            if let Some(text) = values.get("insert_text") {
                let _ = self
                    .state
                    .session
                    .execute_command(rocx_commands::CommandRequest::new(
                        rocx_contracts::CommandId::new("edit.insertText").unwrap(),
                        serde_json::json!({ "text": text }),
                    ));
                self.state.sync_chrome_from_session();
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                cx.notify();
            }
            return;
        }
        let outcome = {
            let ctx = EditionActionContext {
                session: &mut self.state.session,
                profile: &self.state.profile,
                values: &values,
            };
            self.state
                .edition_hooks
                .execute_side_panel_command(panel_id, cmd_id, ctx)
        };
        match outcome {
            Ok(out) => {
                if let Some(msg) = out.status_message {
                    self.state
                        .chrome
                        .set_status_banner(crate::state::StatusBannerKind::Success, msg);
                }
                if let Some(effect) = out.effect {
                    self.apply_edition_side_panel_effect(panel_id, effect, window, cx);
                }
                self.state.sync_chrome_from_session();
            }
            Err(err) => {
                self.state
                    .chrome
                    .set_status_banner(crate::state::StatusBannerKind::Error, err);
            }
        }
        cx.notify();
    }

    /// Opens the Document Properties dialog for the active document or an external `.docx` path.
    pub(crate) fn open_document_properties_for_path(
        &mut self,
        target_path: Option<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_docprops_external_path = target_path;
        self.open_dialog_for_kind(crate::state::ActiveDialog::DocumentProperties, window, cx);
    }

    pub(crate) fn apply_edition_side_panel_effect(
        &mut self,
        panel_id: &str,
        effect: EditionSidePanelEffect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match effect {
            EditionSidePanelEffect::RefreshSession => {
                self.state.sync_chrome_from_session();
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
            }
            EditionSidePanelEffect::OpenDocumentProperties { target_path } => {
                self.open_document_properties_for_path(target_path, window, cx);
            }
            EditionSidePanelEffect::OpenPrompt {
                descriptor,
                callback_cmd_id,
            } => {
                self.pending_edition_panel_callback = Some((panel_id.to_owned(), callback_cmd_id));
                self.dialog_host.edition_action.open(descriptor);
                self.open_dialog_for_kind(crate::state::ActiveDialog::EditionAction, window, cx);
            }
            EditionSidePanelEffect::PickPath {
                callback_cmd_id,
                title,
                filters,
                save_mode,
                directory_only,
                default_filename,
            } => {
                self.open_native_edition_path_dialog(
                    panel_id.to_owned(),
                    callback_cmd_id,
                    title,
                    filters,
                    save_mode,
                    directory_only,
                    default_filename,
                    window,
                    cx,
                );
            }
        }
    }
}
