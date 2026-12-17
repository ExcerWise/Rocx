use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rocx_commands::{
    ChromeMode, ClipboardPayload, CommandRequest, DocumentSelection, EditorSession,
    MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_IMAGE_BYTES, PasteMode, PathSandbox, SessionConfig,
};
use rocx_contracts::CommandId;
use rocx_i18n::Locale;
use rocx_io::FormatId;
use rocx_layout::CaretPosition;
use rocx_layout::limits::MAX_IMAGE_DIMENSION_PX;
use rocx_store::StoryScope;
use serde_json::json;

use super::{
    FileDialogKind, NativeIoError, OsClipboardBackend, SdiLaunchSpec, build_sdi_args,
    default_save_target_for_session, execute_export, execute_import_styles, execute_insert_image,
    execute_new_blank_document, execute_new_from_template, execute_open_file,
    execute_replace_image, execute_save_as, execute_save_as_detailed, execute_save_direct,
    execute_save_direct_detailed, extract_html_fragment, file_filters_for_kind, paste_from_backend,
    png_to_rgba_image, rgba_image_to_png, scan_personal_templates, sync_copy_or_cut,
};
use crate::profile::{DesktopSettings, ProfilePaths, ProfilePathsDesktopExt as _};
use crate::state::DocumentWindowState;

#[derive(Default)]
struct MockClipboard {
    stored: ClipboardPayload,
}

impl OsClipboardBackend for MockClipboard {
    fn read_payload(&mut self) -> Result<ClipboardPayload, NativeIoError> {
        Ok(self.stored.clone())
    }

    fn write_payload(&mut self, payload: &ClipboardPayload) -> Result<(), NativeIoError> {
        self.stored = payload.clone();
        Ok(())
    }
}

mod clipboard_bridge_trips;
mod png_codecs_html;
