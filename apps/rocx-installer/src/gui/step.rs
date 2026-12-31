use super::*;

fn messages() -> &'static rocx_i18n::Catalog {
    static LOCALE: std::sync::LazyLock<rocx_i18n::Locale> = std::sync::LazyLock::new(|| {
        rocx_i18n::Locale::from_bcp47(&sys_locale::get_locale().unwrap_or_default())
    });
    rocx_i18n::catalog(*LOCALE)
}

fn label(key: &'static str) -> &'static str {
    messages().get(key).unwrap_or(key)
}

fn message(key: &'static str, params: &[(&str, &str)]) -> String {
    messages()
        .format(key, params)
        .unwrap_or_else(|_| label(key).to_owned())
}

enum WorkerMessage {
    Progress(InstallProgressEvent),
    Finished {
        outcome: Result<InstallReport, String>,
        status: Option<InstallStatus>,
    },
}

impl InstallerWizardView {
    pub(super) fn new(
        identity: InstallIdentity,
        post_install_hook: Option<PostInstallHook>,
        cx: &mut Context<Self>,
    ) -> Self {
        let engine = Arc::new(InstallEngine::new(identity, NativeBackend::default()));
        let state = InstallerWizardState::from_engine(&engine);
        let is_dark = cx.theme().is_dark();
        let cached_logo = rasterize_logo(is_dark, cx).map(|img| (is_dark, img));
        Self {
            state,
            engine,
            post_install_hook,
            cached_logo,
            progress_task: None,
        }
    }

    pub(super) fn advance_or_run(&mut self, cx: &mut Context<Self>) {
        if self.state.in_progress {
            return;
        }
        let next = self.state.next_step_kind();
        if next == WizardStep::Result {
            self.start_background_execution(cx);
        } else {
            self.state.step = next;
        }
        cx.notify();
    }

    fn start_background_execution(&mut self, cx: &mut Context<Self>) {
        let action = self.state.action;
        let initial_message = match action {
            WizardAction::InstallOrUpgrade => "Verifying installer payload...",
            WizardAction::ModifyAssociations => "Updating document type associations...",
            WizardAction::Uninstall => "Removing Rocx...",
        };
        self.state.begin_progress(initial_message);

        let engine = Arc::clone(&self.engine);
        let post_install_hook = self.post_install_hook.clone();
        let scope = self.state.scope;
        let custom_dir = self.state.custom_dir.clone();
        let associations = self.state.associations.clone();
        let add_to_path = self.state.add_to_path;
        let desktop_shortcut = self.state.desktop_shortcut;
        let purge_profile = self.state.purge_profile;

        let (tx, rx) = mpsc::channel::<WorkerMessage>();
        std::thread::spawn(move || {
            let mut send_progress = |ev: InstallProgressEvent| {
                let _ = tx.send(WorkerMessage::Progress(ev));
            };
            let outcome = match action {
                WizardAction::InstallOrUpgrade => {
                    send_progress(InstallProgressEvent::phase(
                        1,
                        5,
                        "Verifying installer payload...",
                    ));
                    match resolve_payload_source(None) {
                        Ok(payload) => engine
                            .install(
                                &InstallOptions {
                                    scope,
                                    install_dir: custom_dir.clone(),
                                    associations,
                                    add_to_path,
                                    desktop_shortcut,
                                    payload,
                                    dry_run: false,
                                },
                                &mut send_progress,
                            )
                            .map_err(|e| e.to_string())
                            .and_then(|report| {
                                if let Some(hook) = post_install_hook {
                                    hook(scope)?;
                                }
                                Ok(report)
                            }),
                        Err(e) => Err(e.to_string()),
                    }
                }
                WizardAction::ModifyAssociations => engine
                    .modify_associations_with_progress(
                        &ModifyAssociationsOptions {
                            scope,
                            install_dir: custom_dir.clone(),
                            desktop_exe_override: None,
                            associations,
                            dry_run: false,
                        },
                        &mut send_progress,
                    )
                    .map_err(|e| e.to_string()),
                WizardAction::Uninstall => engine
                    .uninstall(
                        &UninstallOptions {
                            scope,
                            install_dir: custom_dir.clone(),
                            purge_profile,
                            dry_run: false,
                        },
                        &mut send_progress,
                    )
                    .map_err(|e| e.to_string()),
            };
            let status = if outcome.is_ok() {
                engine.query_status(scope, custom_dir.as_deref(), None).ok()
            } else {
                None
            };
            let _ = tx.send(WorkerMessage::Finished { outcome, status });
        });

        let task = cx.spawn(async move |weak, cx| {
            loop {
                let mut batch = Vec::new();
                let mut finished = None;
                let mut disconnected = false;
                loop {
                    match rx.try_recv() {
                        Ok(WorkerMessage::Progress(ev)) => batch.push(ev),
                        Ok(WorkerMessage::Finished { outcome, status }) => {
                            finished = Some((outcome, status));
                            break;
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }

                let is_finished = finished.is_some();
                if !batch.is_empty() || is_finished || disconnected {
                    let updated = cx.update(|app| {
                        weak.update(app, |view, cx| {
                            for ev in &batch {
                                view.state.apply_progress(ev);
                            }
                            if let Some((outcome, status)) = finished.take() {
                                view.state.finish_progress(outcome, status);
                                view.progress_task = None;
                            } else if disconnected && view.state.in_progress {
                                view.state.finish_progress(
                                    Err("Installer worker terminated unexpectedly.".to_owned()),
                                    None,
                                );
                                view.progress_task = None;
                            }
                            cx.notify();
                        })
                    });
                    if updated.is_err() || is_finished || disconnected {
                        break;
                    }
                }

                cx.background_executor()
                    .timer(Duration::from_millis(30))
                    .await;
            }
        });
        self.progress_task = Some(task);
    }

    pub(super) fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let is_dark = theme.is_dark();
        let logo_el = self
            .cached_logo
            .as_ref()
            .filter(|(d, _)| *d == is_dark)
            .map(|(_, image)| {
                img(ImageSource::Render(Arc::clone(image)))
                    .w(px(160.0))
                    .h(px(64.0))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            })
            .unwrap_or_else(|| {
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .child(format!(
                        "{} Setup",
                        self.engine.identity().edition.display_name
                    ))
                    .into_any_element()
            });

        let subtitle = match self.state.step {
            WizardStep::Welcome => label("installer.welcome"),
            WizardStep::Options => label("installer.options"),
            WizardStep::Associations => label("installer.associations"),
            WizardStep::Progress => match self.state.action {
                WizardAction::InstallOrUpgrade => "Installing Rocx...",
                WizardAction::ModifyAssociations => "Applying document associations...",
                WizardAction::Uninstall => "Uninstalling Rocx...",
            },
            WizardStep::Result => label("installer.summary"),
        };

        h_flex()
            .w_full()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .pb_3()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex().items_center().gap_3().child(logo_el).child(
                    v_flex()
                        .child(
                            div()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(message(
                                    "installer.title",
                                    &[("version", &env!("CARGO_PKG_VERSION").to_string())],
                                )),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(subtitle),
                        ),
                ),
            )
            .into_any_element()
    }

    pub(super) fn render_welcome_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let installed = self
            .state
            .existing_status
            .as_ref()
            .is_some_and(|s| s.installed);
        let status_line = if let Some(ref st) = self.state.existing_status
            && st.installed
        {
            message(
                "installer.detected",
                &[
                    ("path", &st.install_dir.display().to_string()),
                    ("version", st.installed_version.as_deref().unwrap_or("?")),
                ],
            )
        } else {
            label("installer.absent").to_owned()
        };

        let content = v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(status_line),
            )
            .child(action_card(
                "act-install",
                if installed {
                    label("installer.upgrade")
                } else {
                    label("installer.install")
                },
                label("installer.installDetail"),
                self.state.action == WizardAction::InstallOrUpgrade,
                cx.listener(|this, _, _, cx| {
                    this.state.set_action(WizardAction::InstallOrUpgrade);
                    cx.notify();
                }),
                cx,
            ))
            .child(action_card(
                "act-assoc",
                label("installer.modify"),
                label("installer.modifyDetail"),
                self.state.action == WizardAction::ModifyAssociations,
                cx.listener(|this, _, _, cx| {
                    this.state.set_action(WizardAction::ModifyAssociations);
                    cx.notify();
                }),
                cx,
            ))
            .child(action_card(
                "act-uninstall",
                label("installer.uninstall"),
                label("installer.uninstallDetail"),
                self.state.action == WizardAction::Uninstall,
                cx.listener(|this, _, _, cx| {
                    this.state.set_action(WizardAction::Uninstall);
                    cx.notify();
                }),
                cx,
            ));

        scrollable_step_body("installer-welcome-scroll", content).into_any_element()
    }

    pub(super) fn render_options_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let is_uninstall = self.state.action == WizardAction::Uninstall;
        let dir_text = self.state.effective_install_dir().display().to_string();

        let mut body = v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label("installer.scope")),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        pill_btn(
                            "scope-user",
                            label("installer.user"),
                            self.state.scope == InstallScope::User,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.set_scope(InstallScope::User, &this.engine);
                            cx.notify();
                        })),
                    )
                    .child(
                        pill_btn(
                            "scope-system",
                            label("installer.system"),
                            self.state.scope == InstallScope::System,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.set_scope(InstallScope::System, &this.engine);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label("installer.directory")),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .h_8()
                            .items_center()
                            .overflow_hidden()
                            .px_3()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.secondary)
                            .text_sm()
                            .child(div().w_full().truncate().child(dir_text)),
                    )
                    .child(
                        Button::new("browse-dir")
                            .outline()
                            .label(label("installer.browse"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let start = this.state.effective_install_dir().clone();
                                if let Some(picked) =
                                    rfd::FileDialog::new().set_directory(start).pick_folder()
                                {
                                    this.state.custom_dir = Some(picked);
                                    cx.notify();
                                }
                            })),
                    ),
            );

        if is_uninstall {
            body = body.child(
                Checkbox::new("chk-purge")
                    .label(label("installer.deleteProfile"))
                    .checked(self.state.purge_profile)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.purge_profile = !this.state.purge_profile;
                        cx.notify();
                    })),
            );
        } else {
            body = body
                .child(
                    Checkbox::new("chk-path")
                        .label(label("installer.path"))
                        .checked(self.state.add_to_path)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.add_to_path = !this.state.add_to_path;
                            cx.notify();
                        })),
                )
                .child(
                    Checkbox::new("chk-desktop")
                        .label(label("installer.shortcut"))
                        .checked(self.state.desktop_shortcut)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.desktop_shortcut = !this.state.desktop_shortcut;
                            cx.notify();
                        })),
                );
        }
        scrollable_step_body("installer-options-scroll", body).into_any_element()
    }

    pub(super) fn render_associations_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let active_preset = self.state.associations.matching_preset();
        let presets = h_flex()
            .flex_shrink_0()
            .gap_2()
            .flex_wrap()
            .child(
                pill_btn(
                    "pre-rec",
                    label("dialogs.settings.assocPresetRecommended"),
                    active_preset == Some(AssociationPreset::Recommended),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.apply_preset(AssociationPreset::Recommended);
                    cx.notify();
                })),
            )
            .child(
                pill_btn(
                    "pre-office",
                    label("dialogs.settings.assocPresetOffice"),
                    active_preset == Some(AssociationPreset::Office),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.apply_preset(AssociationPreset::Office);
                    cx.notify();
                })),
            )
            .child(
                pill_btn(
                    "pre-all",
                    message(
                        "installer.all",
                        &[("count", &ASSOCIATION_CATALOG.len().to_string())],
                    ),
                    active_preset == Some(AssociationPreset::All),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.apply_preset(AssociationPreset::All);
                    cx.notify();
                })),
            )
            .child(
                pill_btn(
                    "pre-none",
                    label("dialogs.settings.assocPresetNone"),
                    active_preset == Some(AssociationPreset::None),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.apply_preset(AssociationPreset::None);
                    cx.notify();
                })),
            );

        let mut list = v_flex().gap_3();
        for group in AssociationGroup::ALL {
            let mut group_col = v_flex().gap_1().child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child(label(group.label_key())),
            );
            for spec in ASSOCIATION_CATALOG.iter().filter(|s| s.group == group) {
                let fmt = spec.format.clone();
                let exts = spec
                    .extensions
                    .iter()
                    .map(|e| format!(".{e}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let suffix = if spec.import_only {
                    " (imports into editable doc)"
                } else {
                    ""
                };
                let label = format!("{} ({exts}){suffix}", spec.display_name);
                let checked = self.state.associations.contains(&fmt);
                group_col = group_col.child(
                    Checkbox::new(SharedString::from(format!("assoc-{}", spec.id)))
                        .label(label)
                        .checked(checked)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.toggle_format(fmt.clone());
                            cx.notify();
                        })),
                );
            }
            list = list.child(group_col);
        }

        v_flex()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .min_w_0()
            .gap_3()
            .child(
                div()
                    .flex_shrink_0()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(label("installer.choose")),
            )
            .child(presets)
            .child(associations_list_frame(
                associations_list_viewport(list),
                theme.border,
                theme.background,
            ))
            .into_any_element()
    }

    pub(super) fn render_progress_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let clamped = self.state.progress_fraction.clamp(0.0, 1.0);
        let percent = (clamped * 100.0).round() as u8;
        let step_label = if self.state.progress_total_steps > 0 {
            format!(
                "Step {} of {}",
                self.state.progress_step.max(1),
                self.state.progress_total_steps
            )
        } else {
            "Preparing...".to_owned()
        };
        let active_detail = self.state.progress_detail.clone().unwrap_or_default();

        let mut log_col = v_flex().gap_1();
        for entry in &self.state.progress_log {
            log_col = log_col.child(
                div()
                    .text_xs()
                    .line_height(relative(1.35))
                    .min_h(px(18.0))
                    .text_color(theme.muted_foreground)
                    .child(entry.clone()),
            );
        }

        v_flex()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .min_w_0()
            .gap_3()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(relative(1.35))
                            .min_h(px(22.0))
                            .child(step_label),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(relative(1.35))
                            .min_h(px(22.0))
                            .text_color(theme.muted_foreground)
                            .child(format!("{percent}%")),
                    ),
            )
            .child(
                div().flex_shrink_0().w_full().child(
                    Progress::new("installer-progress")
                        .color(theme.primary)
                        .value(clamped * 100.0),
                ),
            )
            .child(
                v_flex()
                    .flex_shrink_0()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .line_height(relative(1.35))
                            .min_h(px(22.0))
                            .child(self.state.progress_message.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .line_height(relative(1.35))
                            .min_h(px(20.0))
                            .overflow_hidden()
                            .text_color(theme.muted_foreground)
                            .child(active_detail),
                    ),
            )
            .child(associations_list_frame(
                progress_log_viewport(log_col),
                theme.border,
                theme.background,
            ))
            .into_any_element()
    }

    pub(super) fn render_result_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        if let Some(ref err) = self.state.last_error {
            let err_col = v_flex().gap_3().child(
                div()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.danger)
                    .text_sm()
                    .child(message("installer.failed", &[("err", &err.to_string())])),
            );
            return scrollable_step_body("installer-result-error-scroll", err_col)
                .into_any_element();
        }

        let Some(ref report) = self.state.last_report else {
            return div().child(label("installer.completed")).into_any_element();
        };

        let formats_str = if report.registered_formats.is_empty() {
            label("dialogs.settings.assocPresetNone").to_owned()
        } else {
            report.registered_formats.join(", ")
        };

        let mut col = v_flex()
            .gap_3()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label("installer.success")),
            )
            .child(div().text_sm().child(message(
                "installer.location",
                &[("path", &report.install_dir.display().to_string())],
            )))
            .child(div().text_sm().child(message(
                "installer.registered",
                &[("formats_str", &formats_str.to_string())],
            )));

        for note in &report.notes {
            col = col.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(note.clone()),
            );
        }

        let mut actions = h_flex().flex_shrink_0().gap_2().pt_2();
        if self.state.action != WizardAction::Uninstall {
            let exe = self
                .engine
                .backend()
                .desktop_executable_path(self.engine.identity(), &report.install_dir);
            if exe.is_file() {
                actions = actions.child(
                    Button::new("launch-rocx")
                        .primary()
                        .label(label("installer.launch"))
                        .on_click(move |_, _, cx| {
                            let _ = Command::new(&exe).spawn();
                            cx.quit();
                        }),
                );
            }
        }
        if PlatformKind::current() == PlatformKind::Windows
            && report.requires_os_default_apps_confirmation
        {
            actions = actions.child(
                Button::new("open-win-defaults")
                    .outline()
                    .label(label("dialogs.settings.assocOpenOsDefaults"))
                    .on_click(cx.listener(|this, _, _, _| {
                        let _ = this.engine.open_os_default_apps_settings(this.state.scope);
                    })),
            );
        }
        v_flex()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .min_w_0()
            .gap_3()
            .child(scrollable_step_body("installer-result-scroll", col))
            .child(actions)
            .into_any_element()
    }

    pub(super) fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let busy = self.state.in_progress;
        let can_back = !busy
            && (matches!(
                self.state.step,
                WizardStep::Options | WizardStep::Associations
            ) || (self.state.step == WizardStep::Result && self.state.last_error.is_some()));

        let mut row = h_flex()
            .w_full()
            .flex_shrink_0()
            .pt_3()
            .border_t_1()
            .border_color(theme.border)
            .justify_between();

        row = row.child(
            Button::new("wiz-back")
                .outline()
                .label(label("installer.back"))
                .disabled(!can_back)
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.state.in_progress {
                        this.state.go_back();
                        cx.notify();
                    }
                })),
        );

        let mut right = h_flex().gap_2();
        if self.state.step == WizardStep::Result {
            right = right.child(
                Button::new("wiz-finish")
                    .primary()
                    .label(label("installer.close"))
                    .on_click(|_, _, cx| cx.quit()),
            );
        } else {
            let next_label = if busy {
                "Working..."
            } else if self.state.next_step_kind() == WizardStep::Result {
                match self.state.action {
                    WizardAction::InstallOrUpgrade => label("installer.installButton"),
                    WizardAction::ModifyAssociations => label("dialogs.settings.assocApply"),
                    WizardAction::Uninstall => label("installer.uninstallButton"),
                }
            } else {
                label("installer.next")
            };
            right = right
                .child(
                    Button::new("wiz-cancel")
                        .outline()
                        .label(label("installer.cancel"))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.state.in_progress {
                                cx.quit();
                            }
                        })),
                )
                .child(
                    Button::new("wiz-next")
                        .primary()
                        .label(next_label)
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.advance_or_run(cx);
                        })),
                );
        }
        row.child(right).into_any_element()
    }
}
