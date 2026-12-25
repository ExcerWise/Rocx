use super::*;
use gpui_kit::WeakEntity;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use rocx_app_core::edition::WorkspaceMenu;

type WorkspaceHistory = Result<Vec<(String, PathBuf)>, String>;

#[derive(Clone)]
pub(super) struct WorkspaceSubmenu {
    pub labels: WorkspaceMenu,
    pub view: WeakEntity<AppWorkspaceView>,
    active: Option<PathBuf>,
    entries: std::rc::Rc<WorkspaceHistory>,
}

impl WorkspaceSubmenu {
    pub fn populate(&self, menu: PopupMenu) -> PopupMenu {
        let new = self.view.clone();
        let open = self.view.clone();
        let close = self.view.clone();
        let labels = self.labels;
        let mut menu = menu
            .scrollable(true)
            .item(PopupMenuItem::new(labels.new).on_click(move |_, win, app| {
                let _ = new.update(app, |view, cx| view.launch_workspace(None, win, cx));
            }))
            .item(
                PopupMenuItem::new(labels.open).on_click(move |_, win, app| {
                    let _ = open.update(app, |view, cx| view.pick_workspace(labels.title, win, cx));
                }),
            )
            .item(
                PopupMenuItem::new(labels.close)
                    .disabled(self.active.is_none())
                    .on_click(move |_, win, app| {
                        let _ = close.update(app, |view, cx| {
                            view.flush_library_settings_persist();
                            view.close_backstage(win, cx);
                            match view.state.close_workspace() {
                                Ok(()) => {
                                    view.library_scanned_roots.clear();
                                    view.library_model = None;
                                    view.library_search_paths = None;
                                    view.library_content_matches = None;
                                    view.document_library_search_input = None;
                                    view.library_due_picker = None;
                                    view.trigger_library_folder_scan(cx);
                                }
                                Err(err) => view.state.chrome.last_status_banner = Some(err),
                            }
                            cx.notify();
                        });
                    }),
            );
        // Classic builds its child menus synchronously inside an update of the view.
        // Use the captured data here and access the view only in click handlers.
        match self.entries.as_ref() {
            Ok(entries) => {
                if !entries.is_empty() {
                    menu = menu.separator();
                }
                for (name, path) in entries.iter().cloned() {
                    let weak = self.view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(name)
                            .checked(self.active.as_deref() == Some(path.as_path()))
                            .on_click(move |_, win, app| {
                                let _ = weak.update(app, |view, cx| {
                                    view.launch_workspace(Some(&path), win, cx)
                                });
                            }),
                    );
                }
            }
            Err(err) => {
                menu = menu
                    .separator()
                    .item(PopupMenuItem::new(err.clone()).disabled(true))
            }
        }
        menu
    }
}

impl AppWorkspaceView {
    pub(super) fn workspace_submenu(&self, view: WeakEntity<Self>) -> Option<WorkspaceSubmenu> {
        Some(WorkspaceSubmenu {
            labels: self
                .state
                .edition_hooks
                .workspace_menu(&self.state.session)?,
            view,
            active: self.state.active_workspace_path().map(PathBuf::from),
            entries: std::rc::Rc::new(
                self.state
                    .edition_hooks
                    .known_workspaces(&self.state.session, &self.state.profile),
            ),
        })
    }

    fn pick_workspace(&mut self, title: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.async_file_dialog_active {
            return;
        }
        self.close_backstage(window, cx);
        self.async_file_dialog_active = true;
        let picker = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .add_filter(title, &["workspace"]);
        let weak = cx.entity().downgrade();
        let handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            let file = picker.pick_file().await;
            let _ = handle.update(cx, |_, win, app| {
                let _ = weak.update(app, |view, cx| {
                    view.async_file_dialog_active = false;
                    if let Some(file) = file {
                        view.launch_workspace(Some(file.path()), win, cx);
                    }
                });
            });
        })
        .detach();
    }

    fn launch_workspace(
        &mut self,
        path: Option<&std::path::Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_backstage(window, cx);
        match self.state.edition_hooks.prepare_workspace_window(
            &self.state.session,
            &self.state.profile,
            path,
        ) {
            Ok(path) => self.spawn_workspace_window(path),
            Err(err) => self.state.chrome.last_status_banner = Some(err),
        }
        cx.notify();
    }
}
