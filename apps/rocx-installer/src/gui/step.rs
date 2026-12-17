use super::*;

impl InstallerWizardView {
    pub(super) fn new(identity: InstallIdentity, cx: &mut Context<Self>) -> Self {
        let engine = InstallEngine::new(identity, NativeBackend::default());
        let state = InstallerWizardState::from_engine(&engine);
        let is_dark = cx.theme().is_dark();
        let cached_logo = rasterize_logo(is_dark, cx).map(|img| (is_dark, img));
        Self {
            state,
            engine,
            cached_logo,
        }
    }

    pub(super) fn advance_or_run(&mut self, cx: &mut Context<Self>) {
        let next = self.state.next_step_kind();
        if next == WizardStep::Result {
            self.state.execute_with_engine(&self.engine, None);
        } else {
            self.state.step = next;
        }
        cx.notify();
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
            WizardStep::Welcome => "Setup & Document Type Registration",
            WizardStep::Options => "Installation Scope & Location",
            WizardStep::Associations => "Optional Document-Type Associations",
            WizardStep::Result => "Setup Summary",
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
                                .child(format!("Rocx Installer v{}", env!("CARGO_PKG_VERSION"))),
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
            format!(
                "Existing installation detected at {} (version {}).",
                st.install_dir.display(),
                st.installed_version.as_deref().unwrap_or("unknown")
            )
        } else {
            "Rocx is not currently installed for this scope.".to_owned()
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
                    "Upgrade / Reinstall Rocx"
                } else {
                    "Install Rocx"
                },
                "Install the Rocx editor, CLI (`rocx-cli`), and sandbox worker, and choose optional document types.",
                self.state.action == WizardAction::InstallOrUpgrade,
                cx.listener(|this, _, _, cx| {
                    this.state.set_action(WizardAction::InstallOrUpgrade);
                    cx.notify();
                }),
                cx,
            ))
            .child(action_card(
                "act-assoc",
                "Modify Document-Type Associations",
                "Register or clear supported formats (.docx, .dotx, .odt, .md, .pdf, ...) without reinstalling binaries.",
                self.state.action == WizardAction::ModifyAssociations,
                cx.listener(|this, _, _, cx| {
                    this.state.set_action(WizardAction::ModifyAssociations);
                    cx.notify();
                }),
                cx,
            ))
            .child(action_card(
                "act-uninstall",
                "Uninstall Rocx",
                "Remove Rocx binaries, shortcuts, PATH entry, and Rocx-owned file associations.",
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
                    .child("Installation Scope"),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        pill_btn(
                            "scope-user",
                            "Per-User (Recommended)",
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
                            "System-Wide (All Users)",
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
                    .child("Installation Directory"),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.secondary)
                            .text_sm()
                            .child(dir_text),
                    )
                    .child(
                        Button::new("browse-dir")
                            .outline()
                            .label("Browse...")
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
                    .label("Also delete user profile data (Normal.dotx, settings, recovery)")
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
                        .label("Add rocx-cli to PATH")
                        .checked(self.state.add_to_path)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.add_to_path = !this.state.add_to_path;
                            cx.notify();
                        })),
                )
                .child(
                    Checkbox::new("chk-desktop")
                        .label("Create Desktop shortcut")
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
                    "Recommended (.docx, .dotx)",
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
                    "Office & Rich Text",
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
                    format!("All Supported ({})", ASSOCIATION_CATALOG.len()),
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
                    "None",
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
                    .child(group.display_name()),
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
                    .child("Select optional document types to open with Rocx (can be changed anytime in Settings):"),
            )
            .child(presets)
            .child(associations_list_frame(
                associations_list_viewport(list),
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
                    .child(format!("Setup failed: {err}")),
            );
            return scrollable_step_body("installer-result-error-scroll", err_col)
                .into_any_element();
        }

        let Some(ref report) = self.state.last_report else {
            return div().child("Completed.").into_any_element();
        };

        let formats_str = if report.registered_formats.is_empty() {
            "None".to_owned()
        } else {
            report.registered_formats.join(", ")
        };

        let mut col = v_flex()
            .gap_3()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Setup completed successfully."),
            )
            .child(
                div()
                    .text_sm()
                    .child(format!("Location: {}", report.install_dir.display())),
            )
            .child(
                div()
                    .text_sm()
                    .child(format!("Registered document formats: {formats_str}")),
            );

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
                        .label("Launch Rocx")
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
                    .label("Open Windows Default Apps")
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
        let can_back = matches!(
            self.state.step,
            WizardStep::Options | WizardStep::Associations
        ) || (self.state.step == WizardStep::Result
            && self.state.last_error.is_some());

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
                .label("Back")
                .disabled(!can_back)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.go_back();
                    cx.notify();
                })),
        );

        let mut right = h_flex().gap_2();
        if self.state.step == WizardStep::Result {
            right = right.child(
                Button::new("wiz-finish")
                    .primary()
                    .label("Close")
                    .on_click(|_, _, cx| cx.quit()),
            );
        } else {
            let next_label = if self.state.next_step_kind() == WizardStep::Result {
                match self.state.action {
                    WizardAction::InstallOrUpgrade => "Install",
                    WizardAction::ModifyAssociations => "Apply Associations",
                    WizardAction::Uninstall => "Uninstall",
                }
            } else {
                "Next"
            };
            right = right
                .child(
                    Button::new("wiz-cancel")
                        .outline()
                        .label("Cancel")
                        .on_click(|_, _, cx| cx.quit()),
                )
                .child(
                    Button::new("wiz-next")
                        .primary()
                        .label(next_label)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.advance_or_run(cx);
                        })),
                );
        }
        row.child(right).into_any_element()
    }
}
