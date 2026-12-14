//! GitHub Releases update notification, download progress, and installer launch dialog.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Styled as _, WeakEntity, div, px,
};
use rocx_i18n::Catalog;

use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::slot_widgets::lucide_15_icon;
use crate::updater::{
    AvailableUpdate, DownloadProgress, GITHUB_RELEASES_WEB_URL, UpdateCheckOutcome, UpdateError,
    format_byte_size, should_notify_startup_update,
};

use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, close_active_modal, dialog_footer_close_only, error_banner, fmt_key,
    run_on_workspace_window, scrollable_dialog_body,
};

/// Active phase displayed inside [`ActiveDialog::UpdateCheck`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum UpdateDialogPhase {
    #[default]
    Idle,
    Checking,
    UpToDate {
        current_version: String,
    },
    Available(AvailableUpdate),
    Downloading {
        update: AvailableUpdate,
        downloaded_bytes: u64,
        total_bytes: u64,
    },
    ReadyToInstall {
        update: AvailableUpdate,
        installer_path: PathBuf,
    },
    Error {
        message: String,
        release_url: String,
    },
}

/// Persistent host state for startup/on-demand GitHub Releases update checks.
#[derive(Debug, Clone, Default)]
pub(crate) struct UpdateDialogState {
    pub(crate) phase: UpdateDialogPhase,
    pub(crate) triggered_manually: bool,
    pub(crate) pending_startup_update: Option<AvailableUpdate>,
    pub(crate) active_download: Option<DownloadProgress>,
    pub(crate) check_generation: u64,
}

impl UpdateDialogState {
    /// Transitions into `Checking` for an on-demand check and returns the new generation token.
    pub(crate) fn begin_manual_check(&mut self) -> u64 {
        self.cancel_active_download();
        self.pending_startup_update = None;
        self.triggered_manually = true;
        self.check_generation = self.check_generation.wrapping_add(1);
        self.phase = UpdateDialogPhase::Checking;
        self.check_generation
    }

    /// Cancels any active streamed download and resets the phase if currently downloading.
    pub(crate) fn cancel_active_download(&mut self) {
        if let Some(progress) = self.active_download.take() {
            progress.cancel();
        }
        if let UpdateDialogPhase::Downloading { update, .. } = &self.phase {
            self.phase = UpdateDialogPhase::Available(update.clone());
        }
    }

    /// Applies an automatic startup check result; returns `Some(update)` when the user should be notified.
    pub(crate) fn evaluate_startup_check_result(
        &self,
        generation: u64,
        result: Result<UpdateCheckOutcome, UpdateError>,
        dismissed_version: Option<&str>,
    ) -> Option<AvailableUpdate> {
        if self.check_generation != generation {
            return None;
        }
        let outcome = result.ok()?;
        should_notify_startup_update(&outcome, dismissed_version).cloned()
    }

    /// Applies an on-demand `Help -> Check for Updates...` result, ignoring `dismissed_version`.
    pub(crate) fn apply_manual_check_result(
        &mut self,
        generation: u64,
        result: Result<UpdateCheckOutcome, UpdateError>,
        cat: &Catalog,
    ) -> bool {
        if self.check_generation != generation {
            return false;
        }
        self.phase = match result {
            Ok(UpdateCheckOutcome::UpToDate { current_version }) => {
                UpdateDialogPhase::UpToDate { current_version }
            }
            Ok(UpdateCheckOutcome::Available(update)) => UpdateDialogPhase::Available(*update),
            Err(err) => UpdateDialogPhase::Error {
                message: fmt_key(cat, "update.checkError", &[("reason", &err.to_string())]),
                release_url: GITHUB_RELEASES_WEB_URL.to_owned(),
            },
        };
        true
    }
}

pub(super) fn build_update_check_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    match &ws.dialog_host.update.phase {
        UpdateDialogPhase::Idle | UpdateDialogPhase::Checking => {
            build_checking_view(weak, cat, cx)
        }
        UpdateDialogPhase::UpToDate { current_version } => {
            build_up_to_date_view(current_version, weak, cat, cx)
        }
        UpdateDialogPhase::Available(update) => build_available_view(update, weak, cat, cx),
        UpdateDialogPhase::Downloading {
            update,
            downloaded_bytes,
            total_bytes,
        } => build_downloading_view(update, *downloaded_bytes, *total_bytes, weak, cat, cx),
        UpdateDialogPhase::ReadyToInstall {
            update,
            installer_path,
        } => build_ready_view(update, installer_path.as_path(), weak, cat, cx),
        UpdateDialogPhase::Error {
            message,
            release_url,
        } => build_error_view(message, release_url, weak, cat, cx),
    }
}

fn label_line(text: String, bold: bool, muted: bool, cx: &App) -> AnyElement {
    let color = if muted {
        cx.theme().muted_foreground
    } else {
        cx.theme().foreground
    };
    let mut el = div()
        .w_full()
        .text_sm()
        .line_height(px(22.0))
        .text_color(color)
        .child(text);
    if bold {
        el = el.font_weight(FontWeight::SEMIBOLD);
    }
    el.into_any_element()
}

fn build_checking_view(
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let body = vec![scrollable_dialog_body(
        "update-checking-scroll",
        vec![label_line(cat.translate("update.checking"), false, false, cx)],
    )];
    let footer = dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = weak.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (body, footer)
}

fn build_up_to_date_view(
    current_version: &str,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let msg = fmt_key(cat, "update.upToDate", &[("version", current_version)]);
    let body = vec![scrollable_dialog_body(
        "update-uptodate-scroll",
        vec![label_line(msg, false, false, cx)],
    )];
    let footer = dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = weak.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (body, footer)
}

fn build_available_view(
    update: &AvailableUpdate,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let current = env!("CARGO_PKG_VERSION");
    let prompt = fmt_key(
        cat,
        "update.availablePrompt",
        &[("version", &update.version), ("current", current)],
    );
    let current_line = fmt_key(cat, "update.currentVersion", &[("version", current)]);
    let new_line = fmt_key(cat, "update.newVersion", &[("version", &update.version)]);

    let mut items = vec![
        label_line(update.title.clone(), true, false, cx),
        label_line(prompt, false, false, cx),
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_4()
            .child(
                div()
                    .text_xs()
                    .line_height(px(20.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(current_line),
            )
            .child(
                div()
                    .text_xs()
                    .line_height(px(20.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(cx.theme().foreground)
                    .child(new_line),
            )
            .into_any_element(),
    ];

    if let Some(ref asset) = update.installer_asset {
        let size_str = format_byte_size(asset.size_bytes);
        let info = fmt_key(
            cat,
            "update.installerInfo",
            &[("file", &asset.name), ("size", &size_str)],
        );
        items.push(label_line(info, false, true, cx));
    } else {
        items.push(label_line(
            cat.translate("update.noAssetNotice"),
            false,
            true,
            cx,
        ));
    }

    if !update.notes.is_empty() {
        items.push(build_release_notes_box(&update.notes, cat, cx));
    }

    let body = vec![scrollable_dialog_body("update-available-scroll", items)];
    let footer = build_available_footer(update, weak, cat, cx);
    (body, footer)
}

fn build_release_notes_box(notes: &str, cat: &Catalog, cx: &App) -> AnyElement {
    // Keep border on the outer non-scrolling wrapper and reserve scrollbar gutter inside.
    v_flex()
        .w_full()
        .gap_1()
        .child(label_line(cat.translate("update.releaseNotes"), true, false, cx))
        .child(
            div()
                .w_full()
                .h(px(150.0))
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary.opacity(0.35))
                .p_1()
                .child(
                    div()
                        .id("update-release-notes-scroll")
                        .size_full()
                        .overflow_y_scrollbar()
                        .pl(px(8.0))
                        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
                        .py(px(6.0))
                        .child(
                            div()
                                .w_full()
                                .text_xs()
                                .line_height(px(20.0))
                                .text_color(cx.theme().foreground)
                                .child(notes.to_owned()),
                        ),
                ),
        )
        .into_any_element()
}

fn build_available_footer(
    update: &AvailableUpdate,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_skip = weak.clone();
    let skip_version = update.version.clone();
    let release_url = update.html_url.clone();
    let has_installer = update.installer_asset.is_some();

    let primary_btn = if has_installer {
        let w_dl = weak;
        let update_dl = update.clone();
        Button::new("update-download-install")
            .primary()
            .icon(lucide_15_icon(IconName::Download))
            .label(cat.translate("update.downloadAndInstall"))
            .on_click(move |_, _, app| {
                let u = update_dl.clone();
                let _ = w_dl.update(app, |view, cx| {
                    run_on_workspace_window(view, cx, move |view, ws_win, ws_cx| {
                        view.start_update_download(u, ws_win, ws_cx);
                    });
                });
            })
    } else {
        let open_url = release_url.clone();
        Button::new("update-open-page")
            .primary()
            .icon(lucide_15_icon(IconName::ExternalLink))
            .label(cat.translate("update.openReleasePage"))
            .on_click(move |_, _, app| {
                app.open_url(&open_url);
            })
    };

    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            Button::new("update-view-notes")
                .outline()
                .icon(lucide_15_icon(IconName::ExternalLink))
                .label(cat.translate("update.viewReleaseNotes"))
                .on_click(move |_, _, app| {
                    app.open_url(&release_url);
                }),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(
                    Button::new("update-skip-version")
                        .outline()
                        .label(cat.translate("update.skipVersion"))
                        .on_click(move |_, window, app| {
                            let ver = skip_version.clone();
                            let _ = w_skip.update(app, |view, cx| {
                                view.skip_available_update(&ver, window, cx);
                            });
                        }),
                )
                .child(primary_btn),
        )
        .into_any_element()
}

fn build_downloading_view(
    update: &AvailableUpdate,
    downloaded_bytes: u64,
    total_bytes: u64,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let file_name = update
        .installer_asset
        .as_ref()
        .map_or("installer", |a| a.name.as_str());
    let dl_str = format_byte_size(downloaded_bytes);
    let status = if total_bytes > 0 {
        let tot_str = format_byte_size(total_bytes);
        fmt_key(
            cat,
            "update.downloading",
            &[
                ("file", file_name),
                ("downloaded", &dl_str),
                ("total", &tot_str),
            ],
        )
    } else {
        fmt_key(
            cat,
            "update.downloadingUnknownSize",
            &[("file", file_name), ("downloaded", &dl_str)],
        )
    };
    let frac = if total_bytes > 0 {
        (downloaded_bytes as f32 / total_bytes as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let bar = div()
        .w_full()
        .h(px(10.0))
        .rounded_sm()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(gpui_kit::relative(frac))
                .bg(cx.theme().primary),
        )
        .into_any_element();

    let body = vec![scrollable_dialog_body(
        "update-downloading-scroll",
        vec![
            label_line(update.title.clone(), true, false, cx),
            label_line(status, false, false, cx),
            bar,
        ],
    )];

    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .w_full()
        .child(
            Button::new("update-cancel-download")
                .outline()
                .label(cat.translate("update.cancel"))
                .on_click(move |_, _, app| {
                    let _ = weak.update(app, |view, cx| {
                        view.dialog_host.update.cancel_active_download();
                        cx.notify();
                    });
                }),
        )
        .into_any_element();
    (body, footer)
}

fn build_ready_view(
    update: &AvailableUpdate,
    installer_path: &Path,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let body = vec![scrollable_dialog_body(
        "update-ready-scroll",
        vec![
            label_line(update.title.clone(), true, false, cx),
            label_line(cat.translate("update.readyToInstall"), false, false, cx),
        ],
    )];
    let w_install = weak.clone();
    let path_install = installer_path.to_path_buf();
    let u_install = update.clone();
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .w_full()
        .gap_2()
        .child(
            Button::new("update-ready-close")
                .outline()
                .label(cat.translate("dialogs.close"))
                .on_click(move |_, window, app| {
                    let _ = weak.update(app, |view, cx| close_active_modal(view, window, cx));
                }),
        )
        .child(
            Button::new("update-install-now")
                .primary()
                .icon(lucide_15_icon(IconName::Download))
                .label(cat.translate("update.installNow"))
                .on_click(move |_, _, app| {
                    let p = path_install.clone();
                    let u = u_install.clone();
                    let _ = w_install.update(app, |view, cx| {
                        run_on_workspace_window(view, cx, move |view, ws_win, ws_cx| {
                            view.proceed_with_downloaded_update(u, p, ws_win, ws_cx);
                        });
                    });
                }),
        )
        .into_any_element();
    (body, footer)
}

fn build_error_view(
    message: &str,
    release_url: &str,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let mut items = Vec::new();
    items.extend(error_banner(Some(message), cx));
    let body = vec![scrollable_dialog_body("update-error-scroll", items)];
    let w_retry = weak.clone();
    let url = release_url.to_owned();
    let footer = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            Button::new("update-error-open-page")
                .outline()
                .icon(lucide_15_icon(IconName::ExternalLink))
                .label(cat.translate("update.openReleasePage"))
                .on_click(move |_, _, app| {
                    app.open_url(&url);
                }),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(
                    Button::new("update-error-retry")
                        .outline()
                        .icon(lucide_15_icon(IconName::RefreshCw))
                        .label(cat.translate("update.retry"))
                        .on_click(move |_, _, app| {
                            let _ = w_retry.update(app, |view, cx| {
                                run_on_workspace_window(view, cx, |view, ws_win, ws_cx| {
                                    view.start_manual_update_check(ws_win, ws_cx);
                                });
                            });
                        }),
                )
                .child(
                    Button::new("update-error-close")
                        .primary()
                        .label(cat.translate("dialogs.close"))
                        .on_click(move |_, window, app| {
                            let _ = weak.update(app, |view, cx| {
                                if view.state.chrome.active_dialog == ActiveDialog::UpdateCheck {
                                    close_active_modal(view, window, cx);
                                }
                            });
                        }),
                ),
        )
        .into_any_element();
    (body, footer)
}

#[cfg(test)]
mod tests {
    use rocx_i18n::{Locale, catalog};

    use super::{UpdateDialogPhase, UpdateDialogState};
    use crate::updater::{
        AvailableUpdate, DownloadProgress, GITHUB_RELEASES_WEB_URL, UpdateCheckOutcome, UpdateError,
    };

    fn sample_update(version: &str) -> AvailableUpdate {
        AvailableUpdate {
            version: version.to_owned(),
            tag_name: format!("v{version}-windows"),
            title: format!("Rocx v{version}"),
            notes: "Bug fixes".to_owned(),
            html_url: format!("https://github.com/ExcerWise/Rocx/releases/tag/v{version}-windows"),
            published_at: None,
            installer_asset: None,
            checksums_asset: None,
        }
    }

    #[test]
    fn startup_check_respects_dismissed_version_and_stale_generations() {
        let mut st = UpdateDialogState::default();
        let gen0 = st.check_generation;
        let upd = sample_update("0.2.5");

        assert!(
            st.evaluate_startup_check_result(
                gen0,
                Ok(UpdateCheckOutcome::Available(Box::new(upd.clone()))),
                Some("0.2.5"),
            )
            .is_none()
        );
        assert_eq!(
            st.evaluate_startup_check_result(
                gen0,
                Ok(UpdateCheckOutcome::Available(Box::new(upd.clone()))),
                Some("0.2.4"),
            ),
            Some(upd.clone())
        );
        assert!(
            st.evaluate_startup_check_result(
                gen0,
                Err(UpdateError::Http("offline".to_owned())),
                None,
            )
            .is_none()
        );

        let gen1 = st.begin_manual_check();
        assert_eq!(st.phase, UpdateDialogPhase::Checking);
        assert!(st.triggered_manually);
        assert!(
            st.evaluate_startup_check_result(
                gen0,
                Ok(UpdateCheckOutcome::Available(Box::new(upd))),
                None
            )
            .is_none(),
            "stale startup check must not notify after manual check began"
        );
        assert_eq!(gen1, gen0 + 1);
    }

    #[test]
    fn manual_check_ignores_dismissed_version_and_handles_cancel() {
        let mut st = UpdateDialogState::default();
        let gen1 = st.begin_manual_check();
        let cat = catalog(Locale::En);
        let upd = sample_update("0.2.5");

        assert!(st.apply_manual_check_result(
            gen1,
            Ok(UpdateCheckOutcome::Available(Box::new(upd.clone()))),
            cat
        ));
        assert_eq!(st.phase, UpdateDialogPhase::Available(upd.clone()));

        let progress = DownloadProgress::new(100);
        st.active_download = Some(progress.clone());
        st.phase = UpdateDialogPhase::Downloading {
            update: upd.clone(),
            downloaded_bytes: 50,
            total_bytes: 100,
        };
        st.cancel_active_download();
        assert!(progress.is_cancelled());
        assert_eq!(st.phase, UpdateDialogPhase::Available(upd));

        let gen2 = st.begin_manual_check();
        assert!(!st.apply_manual_check_result(
            gen1,
            Ok(UpdateCheckOutcome::UpToDate {
                current_version: "0.2.4".to_owned()
            }),
            cat
        ));
        assert!(st.apply_manual_check_result(
            gen2,
            Err(UpdateError::Http("timeout".to_owned())),
            cat
        ));
        assert!(matches!(
            st.phase,
            UpdateDialogPhase::Error { ref release_url, .. } if release_url == GITHUB_RELEASES_WEB_URL
        ));
    }
}
