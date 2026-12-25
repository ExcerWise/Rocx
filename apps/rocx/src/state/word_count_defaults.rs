//! Global and workspace-scoped persistence for the default word counting method.

use super::{
    DesktopSettings, DocumentWindowState, ProfileError, WordCountDefaultOrigin,
    WordCountDefaultScope, WordCountMethod,
};

impl DocumentWindowState {
    /// Returns whether the active default word counting method comes from global settings,
    /// workspace inheritance, or an explicit workspace override.
    #[must_use]
    pub fn word_count_default_origin(&self) -> WordCountDefaultOrigin {
        match &self.active_workspace {
            None => WordCountDefaultOrigin::Global,
            Some(ws) if ws.current_overrides.contains_key("word_count_method") => {
                WordCountDefaultOrigin::WorkspaceOverride
            }
            Some(_) => WordCountDefaultOrigin::WorkspaceInherited,
        }
    }

    /// Returns the baseline global default [`WordCountMethod`].
    #[must_use]
    pub fn word_count_global_default(&self) -> WordCountMethod {
        self.active_workspace
            .as_ref()
            .map_or(self.settings.word_count_method, |ws| {
                ws.global_baseline.word_count_method
            })
    }

    /// Saves `method` as the default word counting method in either Global or Workspace scope.
    ///
    /// # Errors
    ///
    /// Returns [`ProfileError`] if writing global `settings.json` or workspace overrides fails,
    /// or if [`WordCountDefaultScope::Workspace`] is requested without an active workspace.
    pub fn save_word_count_method_default(
        &mut self,
        method: WordCountMethod,
        scope: WordCountDefaultScope,
    ) -> Result<(), ProfileError> {
        match scope {
            WordCountDefaultScope::Workspace => self.save_word_count_method_for_workspace(method),
            WordCountDefaultScope::Global => self.save_word_count_method_globally(method),
        }
    }

    fn save_word_count_method_for_workspace(
        &mut self,
        method: WordCountMethod,
    ) -> Result<(), ProfileError> {
        let Some(ws) = self.active_workspace.as_mut() else {
            return Err(ProfileError::InvalidData(
                "cannot save workspace word count setting without an active workspace".to_owned(),
            ));
        };
        self.settings.word_count_method = method;
        self.session.set_word_count_method(method);
        let mut prior = ws.current_overrides.clone();
        if let Ok(val) = serde_json::to_value(method) {
            prior.insert("word_count_method".to_owned(), val);
        }
        let overrides =
            crate::profile::diff_workspace_settings(&ws.global_baseline, &self.settings, &prior);
        let doc_lib = serde_json::to_value(&self.settings.document_library).ok();
        self.edition_hooks
            .persist_workspace_settings(&self.profile, &ws.path, &overrides, doc_lib.as_ref())
            .map_err(|err| ProfileError::Io(std::io::Error::other(err)))?;
        ws.current_overrides = overrides;
        Ok(())
    }

    fn save_word_count_method_globally(
        &mut self,
        method: WordCountMethod,
    ) -> Result<(), ProfileError> {
        let settings_path = self.profile.settings_path();
        let sandbox = self.session.sandbox();
        if sandbox.is_confined() && sandbox.resolve_write_path(&settings_path).is_err() {
            return Err(ProfileError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "settings path denied by sandbox",
            )));
        }
        if let Some(ws) = self.active_workspace.as_mut() {
            let mut fresh_global = match std::fs::symlink_metadata(&settings_path) {
                Ok(_) => DesktopSettings::load(&settings_path)?,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    ws.global_baseline.clone()
                }
                Err(err) => return Err(ProfileError::Io(err)),
            };
            fresh_global.word_count_method = method;
            fresh_global.save(&settings_path)?;

            ws.global_baseline.word_count_method = method;
            ws.current_overrides.remove("word_count_method");
            self.settings.word_count_method = method;
            self.session.set_word_count_method(method);

            let overrides = crate::profile::diff_workspace_settings(
                &ws.global_baseline,
                &self.settings,
                &ws.current_overrides,
            );
            let doc_lib = serde_json::to_value(&self.settings.document_library).ok();
            self.edition_hooks
                .persist_workspace_settings(&self.profile, &ws.path, &overrides, doc_lib.as_ref())
                .map_err(|err| ProfileError::Io(std::io::Error::other(err)))?;
            ws.current_overrides = overrides;
            return Ok(());
        }

        self.settings.word_count_method = method;
        self.session.set_word_count_method(method);
        self.sync_and_persist_settings()
    }
}
