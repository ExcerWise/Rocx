use super::*;

impl AppWorkspaceView {
    pub(crate) fn announce_toggle_slot_state(&mut self, slot_or_cmd_id: &str) {
        if let Some(msg) =
            build_toggle_slot_announcement(&self.state.session, &self.state.chrome, slot_or_cmd_id)
        {
            self.a11y_announcer.announce(A11yLivePriority::Polite, msg);
        }
    }

    pub(crate) fn announce_command_error(&mut self, msg: impl AsRef<str>) {
        self.a11y_announcer
            .announce(A11yLivePriority::Assertive, msg);
    }

    pub(super) fn sync_a11y_live_announcements(&mut self, banners: &[DocumentBanner]) {
        let visible_banners: Vec<(u8, String)> = if self.state.chrome.start_screen.visible
            || self.state.chrome.document_library.visible
            || self.state.chrome.backstage_open
        {
            Vec::new()
        } else {
            banners
                .iter()
                .map(|b| (b.kind as u8, b.message.clone()))
                .collect()
        };
        let find_dlg_active = matches!(
            self.state.chrome.active_dialog,
            ActiveDialog::FindReplace { .. }
        );
        let find_dialog_status = find_dlg_active
            .then_some(self.dialog_host.find_replace.status_message.as_deref())
            .flatten();
        let find_dialog_error = find_dlg_active
            .then_some(self.dialog_host.find_replace.error_message.as_deref())
            .flatten();
        let nav_find = if self.state.chrome.is_panel_open(ActivePanel::Navigation)
            && self.nav_tab == NavigationTabKind::Find
            && !self.find_query.trim().is_empty()
        {
            Some((
                self.find_query.as_str(),
                self.active_find_index,
                self.find_matches.len(),
            ))
        } else {
            None
        };
        let track_revisions = read_tracking_settings(self.state.session.package()).track_revisions;
        let obs = WorkspaceA11yObservation {
            doc_id: self.state.session.document_id(),
            locale: self.state.session.locale(),
            view_mode: self.state.session.view_mode(),
            full_screen: self.state.chrome.full_screen,
            track_revisions,
            banners: &visible_banners,
            status_banner: self.state.chrome.last_status_banner.as_deref(),
            find_dialog_status,
            find_dialog_error,
            nav_find,
        };
        self.a11y_tracker.sync(&obs, &mut self.a11y_announcer);
    }
}
