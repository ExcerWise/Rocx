//! UniFFI document session handle, page tile rasterization, IME, slots, and AutoRecover bridge.

use std::sync::Mutex;

use rocx_app_core::ime::DocumentImeController;
use rocx_app_core::tile_cache::{PagePaintCache, RgbaTileCache, TileKey};
use rocx_commands::{
    CommandRequest, EditorSession, resolve_redaction_rects_for_layout, slot_descriptor, slot_state,
};
use rocx_contracts::{CommandId, DocumentViewMode};
use rocx_i18n::catalog;
use rocx_io::FormatId;
use rocx_layout::{HitTestScope, caret_at};
use rocx_paint_ir::kurbo::Point;
use rocx_paint_ir::painter::PaintOptions;
use rocx_recovery::RecoveryStore;
use rocx_render::TileRequest;

use crate::chrome_bridge::{
    AndroidChromeSlot, AndroidClassicMenu, AndroidClassicToolbar, AndroidRibbonTab,
    accessibility_tree_json, classic_menus_projection, classic_toolbars_projection,
    execute_slot_action, qat_slots_projection, ribbon_projection, set_locale,
    side_pane_snapshot_json, translate_key,
};
use crate::error::AndroidFfiError;
use crate::input_bridge::{
    AndroidClipboardData, AndroidSelectionState, context_menu_json, copy_selection_clipboard,
    cut_selection_clipboard, drag_selection_handle, handle_hardware_key, ime_delete_surrounding,
    ime_finish_composing, ime_replace_range, ime_set_composing_in_range, ime_set_selection,
    ime_text_for_range, insert_image_bytes, paste_clipboard, selection_state, tap_select,
};

/// Laid-out page dimensions returned to Android scroll/canvas adapters.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AndroidPageMetrics {
    /// Zero-based page index.
    pub page_index: u32,
    /// Page width in typographic points (`1/72` inch).
    pub width_pt: f64,
    /// Page height in typographic points (`1/72` inch).
    pub height_pt: f64,
}

/// Rectangular HiDPI page tile rasterization request in scaled page space.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AndroidTileRequest {
    /// Zero-based page index to rasterize.
    pub page_index: u32,
    /// Scale factor in `(0.0..=8.0]` (`1.0` = 1 px per pt).
    pub scale_factor: f64,
    /// Tile top-left X coordinate in scaled page pixels.
    pub origin_x_px: u32,
    /// Tile top-left Y coordinate in scaled page pixels.
    pub origin_y_px: u32,
    /// Tile width in physical pixels.
    pub width_px: u32,
    /// Tile height in physical pixels.
    pub height_px: u32,
}

/// Rasterized straight-RGBA8 page tile payload returned across UniFFI.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidTileResult {
    /// Width of the rasterized tile in pixels.
    pub width_px: u32,
    /// Height of the rasterized tile in pixels.
    pub height_px: u32,
    /// Row-major straight RGBA8 bytes (`width_px * height_px * 4`).
    pub pixels: Vec<u8>,
    /// Deterministic display-list hash of the painted page.
    pub content_hash: u64,
}

/// Read-only document lifecycle and layout summary for Android UI state.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AndroidDocumentSummary {
    /// Optional user-facing document filename or title.
    pub display_name: Option<String>,
    /// Opened format identifier (for example `"docx"` or `"pdf"`).
    pub format_id: String,
    /// `true` when unsaved edits exist relative to the last explicit save.
    pub dirty: bool,
    /// `true` when imported from a lossy source format.
    pub lossy: bool,
    /// Total laid-out page count.
    pub page_count: u32,
    /// Visible body word count.
    pub word_count: u64,
    /// Visible body character count (including spaces).
    pub char_count: u64,
    /// Active view mode identifier (for example `"print_layout"`).
    pub view_mode: String,
    /// `true` when dark-canvas rendering is enabled.
    pub dark_canvas: bool,
    /// Active viewport zoom factor (`1.0 == 100%`).
    pub zoom: f64,
}

/// Caret hit-test resolution in page-point coordinates.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AndroidHitTestResult {
    /// Zero-based page index hit by the tap.
    pub page_index: u32,
    /// Target paragraph node identifier.
    pub paragraph_id: u64,
    /// Logical UTF-16 code-unit offset inside the paragraph.
    pub utf16_offset: u32,
    /// Visual caret X coordinate in page points.
    pub x_pt: f64,
    /// Visual caret top Y coordinate in page points.
    pub top_pt: f64,
    /// Visual caret height in page points.
    pub height_pt: f64,
}

/// Live toolbar/ribbon slot availability and toggle state for Android UI controls.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidSlotSnapshot {
    /// Stable slot identifier (for example `"text.bold"`).
    pub id: String,
    /// Localized accessible label for the slot.
    pub label: String,
    /// `true` when the slot may currently be invoked.
    pub enabled: bool,
    /// `true` when the toggle/choice slot is currently active at the selection.
    pub checked: bool,
}

use std::sync::Arc as StdArc;

pub(crate) struct DocumentState {
    pub(crate) session: EditorSession,
    pub(crate) paint_cache: PagePaintCache,
    pub(crate) tile_cache: RgbaTileCache,
}

impl DocumentState {
    pub(crate) fn invalidate_caches(&mut self) {
        self.paint_cache.invalidate_for_edit();
        self.tile_cache.clear();
    }
}

/// Thread-safe handle wrapping an active [`EditorSession`] and its page/tile caches.
#[derive(uniffi::Object)]
pub struct AndroidDocumentHandle {
    pub(crate) state: Mutex<DocumentState>,
}

impl AndroidDocumentHandle {
    pub(crate) fn new(session: EditorSession) -> Self {
        Self {
            state: Mutex::new(DocumentState {
                session,
                paint_cache: PagePaintCache::default(),
                tile_cache: RgbaTileCache::new(),
            }),
        }
    }

    fn lock_state(&self) -> Result<std::sync::MutexGuard<'_, DocumentState>, AndroidFfiError> {
        self.state
            .lock()
            .map_err(|_| AndroidFfiError::internal("document handle mutex poisoned"))
    }
}

#[uniffi::export]
impl AndroidDocumentHandle {
    /// Returns a fresh read-only summary of the active document and layout state.
    pub fn summary(&self) -> Result<AndroidDocumentSummary, AndroidFfiError> {
        let mut guard = self.lock_state()?;
        let _ = guard.session.ensure_layout()?;
        let snap = guard.session.snapshot();
        let display_name = guard.session.lifecycle().display_name.clone();
        Ok(AndroidDocumentSummary {
            display_name,
            format_id: snap.opened_format_id,
            dirty: snap.dirty,
            lossy: snap.lossy_source,
            page_count: u32::try_from(snap.page_count).unwrap_or(u32::MAX),
            word_count: snap.word_count as u64,
            char_count: snap.char_count as u64,
            view_mode: view_mode_to_str(snap.view_mode).to_owned(),
            dark_canvas: snap.dark_canvas,
            zoom: snap.zoom,
        })
    }

    /// Synchronizes document layout and returns page dimensions in typographic points.
    pub fn page_metrics(&self) -> Result<Vec<AndroidPageMetrics>, AndroidFfiError> {
        let mut guard = self.lock_state()?;
        let layout = guard.session.ensure_layout()?;
        Ok(layout
            .pages
            .iter()
            .map(|page| AndroidPageMetrics {
                page_index: u32::try_from(page.page_index).unwrap_or(u32::MAX),
                width_pt: page.width_pt,
                height_pt: page.height_pt,
            })
            .collect())
    }

    /// Switches the document view mode (`"print_layout"`, `"web_layout"`, `"draft"`, `"outline"`, `"read_mode"`, `"print_preview"`).
    pub fn set_view_mode(&self, mode: String) -> Result<(), AndroidFfiError> {
        let parsed = parse_view_mode(&mode)?;
        let mut guard = self.lock_state()?;
        guard.session.set_view_mode(parsed);
        guard.paint_cache.clear();
        guard.tile_cache.clear();
        Ok(())
    }

    /// Updates the quantized reflow viewport width in points (`240..=4096`) used by `web_layout`.
    pub fn set_viewport_width_pt(&self, width_pt: Option<f64>) -> Result<(), AndroidFfiError> {
        if let Some(w) = width_pt
            && (!w.is_finite() || w <= 0.0)
        {
            return Err(AndroidFfiError::invalid_input(
                "viewport width must be a finite positive number",
            ));
        }
        let mut guard = self.lock_state()?;
        guard.session.set_viewport_width_pt(width_pt);
        guard.paint_cache.clear();
        guard.tile_cache.clear();
        Ok(())
    }

    /// Toggles dark-canvas paper and ink adaptation.
    pub fn set_dark_canvas(&self, enabled: bool) -> Result<(), AndroidFfiError> {
        let mut guard = self.lock_state()?;
        guard.session.set_dark_canvas(enabled);
        guard.tile_cache.clear();
        Ok(())
    }

    /// Sets the document viewport zoom factor (`0.20..=6.0`).
    pub fn set_zoom(&self, zoom: f64) -> Result<(), AndroidFfiError> {
        let mut guard = self.lock_state()?;
        guard.session.set_zoom(zoom)?;
        Ok(())
    }

    /// Executes a canonical `rocx-commands` command and returns serialized [`CommandOutcome`](rocx_commands::CommandOutcome) JSON.
    pub fn execute_command(
        &self,
        command_id: String,
        params_json: String,
    ) -> Result<String, AndroidFfiError> {
        let cmd = CommandId::new(&command_id)
            .map_err(|err| AndroidFfiError::invalid_input(err.to_string()))?;
        let params: serde_json::Value = if params_json.trim().is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_str(&params_json)?
        };
        let mut guard = self.lock_state()?;
        let outcome = guard
            .session
            .execute_command(CommandRequest::new(cmd, params))?;
        if outcome.changed
            || command_id.starts_with("doc.setSelection")
            || command_id.starts_with("edit.moveCaret")
            || command_id.starts_with("edit.select")
        {
            guard.invalidate_caches();
        }
        Ok(serde_json::to_string(&outcome)?)
    }

    /// Saves the active document in a natively editable format (`docx`, `dotx`, `markdown`, `odt`, `fodt`, `hwpx`).
    pub fn save_to_bytes(&self, format_id: String) -> Result<Vec<u8>, AndroidFfiError> {
        let fmt = parse_format_id(&format_id)?;
        let mut guard = self.lock_state()?;
        Ok(guard.session.save_to_bytes(fmt)?)
    }

    /// Non-destructively exports the active document into `format_id` bytes (for example `"pdf"`, `"docx"`, `"html"`, `"txt"`).
    pub fn export_to_bytes(&self, format_id: String) -> Result<Vec<u8>, AndroidFfiError> {
        let fmt = parse_format_id(&format_id)?;
        let mut guard = self.lock_state()?;
        Ok(guard.session.export_to_bytes(fmt)?)
    }

    /// Paints and rasterizes one rectangular HiDPI page tile into straight RGBA8 pixels, backed by the CPU tile LRU cache.
    pub fn render_tile_rgba(
        &self,
        req: AndroidTileRequest,
    ) -> Result<AndroidTileResult, AndroidFfiError> {
        validate_tile_request(&req)?;
        let mut guard = self.lock_state()?;
        let page_index = req.page_index as usize;
        let _ = guard.session.ensure_layout()?;
        let layout_arc = guard
            .session
            .cached_layout()
            .cloned()
            .ok_or_else(|| AndroidFfiError::internal("cached layout unavailable after ensure_layout"))?;
        if page_index >= layout_arc.pages.len() {
            return Err(AndroidFfiError::invalid_input(format!(
                "page index {} out of bounds (page count {})",
                req.page_index,
                layout_arc.pages.len()
            )));
        }

        let paint_opts = build_paint_options(&mut guard.session, &layout_arc)?;
        let rev = guard.session.snapshot().revision;
        let _ = guard.paint_cache.sync_revision_arc(rev, &layout_arc, &paint_opts);

        let DocumentState {
            ref session,
            ref mut paint_cache,
            ref mut tile_cache,
            ..
        } = *guard;

        paint_cache
            .ensure_pages_painted(
                &[page_index],
                &layout_arc,
                session.package(),
                session.fonts(),
                &paint_opts,
            )
            .map_err(|err| AndroidFfiError::RenderFailed {
                detail: err.to_string(),
            })?;

        let (page_list, content_hash) = paint_cache
            .page(page_index)
            .ok_or_else(|| AndroidFfiError::internal("painted page missing from cache"))?;

        let tile_key = build_tile_key(page_index, content_hash, &req);
        let tile_req = TileRequest {
            scale_factor: req.scale_factor,
            origin_px: (req.origin_x_px, req.origin_y_px),
            width_px: req.width_px,
            height_px: req.height_px,
        };
        let tile = tile_cache.get_or_render(tile_key, &page_list, &tile_req, session.fonts())?;

        Ok(AndroidTileResult {
            width_px: tile.width_px,
            height_px: tile.height_px,
            pixels: tile.pixels.clone(),
            content_hash,
        })
    }

    /// Trims the per-document CPU RGBA8 tile LRU cache down to at most `max_bytes`.
    pub fn trim_tile_cache(&self, max_bytes: u64) -> Result<(), AndroidFfiError> {
        let mut guard = self.lock_state()?;
        let cap = usize::try_from(max_bytes).unwrap_or(usize::MAX);
        guard.tile_cache.trim_to_bytes(cap);
        Ok(())
    }

    /// Hit-tests `(x_pt, y_pt)` on `page_index` and returns resolved caret coordinates if hit.
    pub fn hit_test(
        &self,
        page_index: u32,
        x_pt: f64,
        y_pt: f64,
    ) -> Result<Option<AndroidHitTestResult>, AndroidFfiError> {
        if !x_pt.is_finite() || !y_pt.is_finite() {
            return Err(AndroidFfiError::invalid_input(
                "hit-test coordinates must be finite",
            ));
        }
        let mut guard = self.lock_state()?;
        let hit = guard
            .session
            .hit_test(page_index as usize, Point::new(x_pt, y_pt), HitTestScope::All)?;
        let Some(hit) = hit else {
            return Ok(None);
        };
        let caret = guard
            .session
            .cached_layout()
            .and_then(|layout| caret_at(layout, &hit.position));
        let (cx, top, height) = match caret {
            Some(rect) => (rect.x_pt, rect.top_pt, rect.height_pt),
            None => (x_pt, y_pt, 12.0),
        };
        Ok(Some(AndroidHitTestResult {
            page_index,
            paragraph_id: hit.position.paragraph_id.0,
            utf16_offset: hit.position.utf16_offset,
            x_pt: cx,
            top_pt: top,
            height_pt: height,
        }))
    }

    /// Returns the active paragraph's projected plain text for Android IME synchronization.
    pub fn active_paragraph_text(&self) -> Result<Option<String>, AndroidFfiError> {
        let guard = self.lock_state()?;
        Ok(DocumentImeController::active_paragraph_text(&guard.session))
    }

    /// Updates or starts an active IME composing preedit span with `text`.
    pub fn ime_set_composing(&self, text: String) -> Result<(), AndroidFfiError> {
        let mut guard = self.lock_state()?;
        let _ = DocumentImeController::replace_and_mark_text_in_range(
            &mut guard.session,
            None,
            &text,
            None,
        )?;
        guard.invalidate_caches();
        Ok(())
    }

    /// Commits `text` to the active IME composition or inserts it at the current selection.
    pub fn ime_commit_text(&self, text: String) -> Result<(), AndroidFfiError> {
        let mut guard = self.lock_state()?;
        let _ = DocumentImeController::replace_text_in_range(&mut guard.session, None, &text)?;
        guard.invalidate_caches();
        Ok(())
    }

    /// Returns live caret, selection rectangles, UTF-16 offsets, and active composing span.
    pub fn selection_state(&self) -> Result<AndroidSelectionState, AndroidFfiError> {
        let mut guard = self.lock_state()?;
        selection_state(&mut guard.session)
    }

    /// Returns active-paragraph plain text sliced by `[start_utf16, end_utf16)`.
    pub fn ime_text_for_range(
        &self,
        start_utf16: u32,
        end_utf16: u32,
    ) -> Result<String, AndroidFfiError> {
        let guard = self.lock_state()?;
        Ok(ime_text_for_range(&guard.session, start_utf16, end_utf16))
    }

    /// Replaces UTF-16 range `[start_utf16, end_utf16)` in the active paragraph with `text`.
    pub fn ime_replace_range(
        &self,
        start_utf16: u32,
        end_utf16: u32,
        text: String,
    ) -> Result<(), AndroidFfiError> {
        let mut guard = self.lock_state()?;
        ime_replace_range(&mut guard.session, start_utf16, end_utf16, &text)?;
        guard.invalidate_caches();
        Ok(())
    }

    /// Sets or updates an IME composing preedit span in `[start_utf16, end_utf16)` with `text`.
    pub fn ime_set_composing_in_range(
        &self,
        start_utf16: u32,
        end_utf16: u32,
        text: String,
    ) -> Result<(), AndroidFfiError> {
        let mut guard = self.lock_state()?;
        ime_set_composing_in_range(&mut guard.session, start_utf16, end_utf16, &text)?;
        guard.invalidate_caches();
        Ok(())
    }

    /// Finishes the active IME composition in-place, committing its preedit text cleanly.
    pub fn ime_finish_composing(&self) -> Result<(), AndroidFfiError> {
        let mut guard = self.lock_state()?;
        ime_finish_composing(&mut guard.session)?;
        guard.invalidate_caches();
        Ok(())
    }

    /// Deletes `before_utf16` and `after_utf16` code units surrounding the active selection.
    pub fn ime_delete_surrounding(
        &self,
        before_utf16: u32,
        after_utf16: u32,
    ) -> Result<(), AndroidFfiError> {
        let mut guard = self.lock_state()?;
        ime_delete_surrounding(&mut guard.session, before_utf16, after_utf16)?;
        guard.invalidate_caches();
        Ok(())
    }

    /// Sets the active paragraph UTF-16 selection range to `[start_utf16, end_utf16)`.
    pub fn ime_set_selection(
        &self,
        start_utf16: u32,
        end_utf16: u32,
    ) -> Result<(), AndroidFfiError> {
        let mut guard = self.lock_state()?;
        ime_set_selection(&mut guard.session, start_utf16, end_utf16)?;
        guard.invalidate_caches();
        Ok(())
    }

    /// Performs single-tap caret, double-tap word, or triple-tap paragraph selection at page coords.
    pub fn tap_select(
        &self,
        page_index: u32,
        x_pt: f64,
        y_pt: f64,
        tap_count: u32,
        extend_selection: bool,
    ) -> Result<AndroidSelectionState, AndroidFfiError> {
        let mut guard = self.lock_state()?;
        let state = tap_select(
            &mut guard.session,
            page_index,
            x_pt,
            y_pt,
            tap_count,
            extend_selection,
        )?;
        guard.invalidate_caches();
        Ok(state)
    }

    /// Updates selection while dragging the start (`is_start_handle`) or end selection handle.
    pub fn drag_selection_handle(
        &self,
        is_start_handle: bool,
        page_index: u32,
        x_pt: f64,
        y_pt: f64,
    ) -> Result<AndroidSelectionState, AndroidFfiError> {
        let mut guard = self.lock_state()?;
        let state = drag_selection_handle(&mut guard.session, is_start_handle, page_index, x_pt, y_pt)?;
        guard.invalidate_caches();
        Ok(state)
    }

    /// Dispatches a hardware keyboard shortcut through `rocx_commands::keymap` and returns the
    /// executed command/slot identifier or `None` if unmatched/unavailable.
    pub fn handle_hardware_key(
        &self,
        key_name: String,
        ctrl: bool,
        shift: bool,
        alt: bool,
        meta: bool,
    ) -> Result<Option<String>, AndroidFfiError> {
        let mut guard = self.lock_state()?;
        let executed = handle_hardware_key(&mut guard.session, &key_name, ctrl, shift, alt, meta)?;
        if executed.is_some() {
            guard.invalidate_caches();
        }
        Ok(executed)
    }

    /// Copies the active selection into an [`AndroidClipboardData`] payload.
    pub fn copy_selection_clipboard(&self) -> Result<AndroidClipboardData, AndroidFfiError> {
        let mut guard = self.lock_state()?;
        copy_selection_clipboard(&mut guard.session)
    }

    /// Cuts the active selection into an [`AndroidClipboardData`] payload and updates caches.
    pub fn cut_selection_clipboard(&self) -> Result<AndroidClipboardData, AndroidFfiError> {
        let mut guard = self.lock_state()?;
        let data = cut_selection_clipboard(&mut guard.session)?;
        guard.invalidate_caches();
        Ok(data)
    }

    /// Pastes `data` using `paste_mode` (`"default"`, `"keep_source"`, `"merge"`, `"plain_text"`).
    pub fn paste_clipboard(
        &self,
        data: AndroidClipboardData,
        paste_mode: String,
    ) -> Result<(), AndroidFfiError> {
        let mut guard = self.lock_state()?;
        paste_clipboard(&mut guard.session, data, &paste_mode)?;
        guard.invalidate_caches();
        Ok(())
    }

    /// Evaluates context-menu proofing, revision, comment, and selection state at `(page_index, x_pt, y_pt)`.
    pub fn context_menu_json(
        &self,
        page_index: u32,
        x_pt: f64,
        y_pt: f64,
    ) -> Result<String, AndroidFfiError> {
        let mut guard = self.lock_state()?;
        let json = context_menu_json(&mut guard.session, page_index, x_pt, y_pt)?;
        guard.invalidate_caches();
        Ok(json)
    }

    /// Inserts raster/SVG image `bytes` at the active caret with optional `alt_text`.
    pub fn insert_image_bytes(
        &self,
        bytes: Vec<u8>,
        filename: String,
        alt_text: Option<String>,
    ) -> Result<(), AndroidFfiError> {
        let mut guard = self.lock_state()?;
        insert_image_bytes(&mut guard.session, &bytes, &filename, alt_text.as_deref())?;
        guard.invalidate_caches();
        Ok(())
    }

    /// Projects the Modern Ribbon tabs, groups, and live evaluated slot states for Android UI.
    pub fn ribbon_projection(&self) -> Result<Vec<AndroidRibbonTab>, AndroidFfiError> {
        let guard = self.lock_state()?;
        Ok(ribbon_projection(&guard.session))
    }

    /// Projects Classic Word dropdown menus with localized labels and evaluated slot states.
    pub fn classic_menus_projection(&self) -> Result<Vec<AndroidClassicMenu>, AndroidFfiError> {
        let guard = self.lock_state()?;
        Ok(classic_menus_projection(&guard.session))
    }

    /// Projects Classic Word compact icon toolbars (`Standard`, `Formatting`).
    pub fn classic_toolbars_projection(&self) -> Result<Vec<AndroidClassicToolbar>, AndroidFfiError> {
        let guard = self.lock_state()?;
        Ok(classic_toolbars_projection(&guard.session))
    }

    /// Projects Quick Access Toolbar slots, sanitized from `custom_slot_ids` or `DEFAULT_QAT_SLOTS` when empty.
    pub fn qat_slots_projection(
        &self,
        custom_slot_ids: Vec<String>,
    ) -> Result<Vec<AndroidChromeSlot>, AndroidFfiError> {
        let guard = self.lock_state()?;
        Ok(qat_slots_projection(&guard.session, &custom_slot_ids))
    }

    /// Executes a chrome slot action with optional JSON parameters and returns serialized outcome JSON.
    pub fn execute_slot_action(
        &self,
        slot_id: String,
        params_json: Option<String>,
    ) -> Result<String, AndroidFfiError> {
        let mut guard = self.lock_state()?;
        let (outcome_json, invalidate) =
            execute_slot_action(&mut guard.session, &slot_id, params_json.as_deref())?;
        if invalidate {
            guard.invalidate_caches();
        }
        Ok(outcome_json)
    }

    /// Updates the session's UI locale from `bcp47_tag` and returns `true` when RTL layout applies.
    pub fn set_locale(&self, bcp47_tag: String) -> Result<bool, AndroidFfiError> {
        let mut guard = self.lock_state()?;
        Ok(set_locale(&mut guard.session, &bcp47_tag))
    }

    /// Translates `key` in the session's active `rocx-i18n` locale catalog.
    pub fn translate_key(&self, key: String) -> Result<String, AndroidFfiError> {
        let guard = self.lock_state()?;
        Ok(translate_key(&guard.session, &key))
    }

    /// Builds a JSON snapshot for one of the 8 side panes (`navigation`, `styles`, `style_inspector`,
    /// `comments`, `reviewing`, `version_history`, `image_settings`, `table_settings`).
    pub fn side_pane_snapshot_json(&self, pane_id: String) -> Result<String, AndroidFfiError> {
        let mut guard = self.lock_state()?;
        side_pane_snapshot_json(&mut guard.session, &pane_id)
    }

    /// Builds a TalkBack virtual accessibility tree JSON payload for `page_index`.
    pub fn accessibility_tree_json(&self, page_index: u32) -> Result<String, AndroidFfiError> {
        let mut guard = self.lock_state()?;
        accessibility_tree_json(&mut guard.session, page_index)
    }

    /// Queries the document's heading outline via `doc.getOutline` and returns JSON.
    pub fn outline_headings_json(&self) -> Result<String, AndroidFfiError> {
        let mut guard = self.lock_state()?;
        let cmd = CommandId::new("doc.getOutline")
            .map_err(|err| AndroidFfiError::internal(err.to_string()))?;
        let outcome = guard
            .session
            .execute_command(CommandRequest::new(cmd, serde_json::json!({})))?;
        Ok(serde_json::to_string(&outcome.data)?)
    }

    /// Evaluates live availability and checked/active state for each requested `slot_ids`.
    pub fn slot_snapshots(
        &self,
        slot_ids: Vec<String>,
    ) -> Result<Vec<AndroidSlotSnapshot>, AndroidFfiError> {
        let guard = self.lock_state()?;
        let cat = catalog(guard.session.locale());
        Ok(slot_ids
            .into_iter()
            .map(|id| {
                let label = slot_descriptor(&id)
                    .map_or_else(|| id.clone(), |desc| cat.translate(desc.label_key));
                let state = slot_state(&guard.session, &id);
                AndroidSlotSnapshot {
                    id,
                    label,
                    enabled: state.enabled,
                    checked: state.active,
                }
            })
            .collect())
    }

    /// Flushes a verified AutoRecover snapshot of the current document into `recovery_dir`.
    pub fn flush_recovery_draft(&self, recovery_dir: String) -> Result<String, AndroidFfiError> {
        let trimmed = recovery_dir.trim();
        if trimmed.is_empty() {
            return Err(AndroidFfiError::invalid_input(
                "recovery_dir must not be empty",
            ));
        }
        let guard = self.lock_state()?;
        let store = RecoveryStore::with_defaults(trimmed)?;
        let doc_id = guard.session.document_id().clone();
        let revision = guard.session.snapshot().revision;
        let display_name = guard.session.lifecycle().display_name.as_deref();
        let meta = store.write_snapshot(&doc_id, revision, guard.session.package(), display_name)?;
        Ok(serde_json::json!({
            "documentId": doc_id.as_str(),
            "generation": meta.generation,
            "revision": meta.revision,
            "sha256Hex": meta.sha256_hex,
        })
        .to_string())
    }
}

fn validate_tile_request(req: &AndroidTileRequest) -> Result<(), AndroidFfiError> {
    if !req.scale_factor.is_finite() || req.scale_factor <= 0.0 || req.scale_factor > 8.0 {
        return Err(AndroidFfiError::invalid_input(format!(
            "invalid tile scale_factor {} (must be in (0.0, 8.0])",
            req.scale_factor
        )));
    }
    if req.width_px == 0 || req.height_px == 0 {
        return Err(AndroidFfiError::invalid_input(format!(
            "tile dimensions {}x{} must be positive",
            req.width_px, req.height_px
        )));
    }
    Ok(())
}

fn build_paint_options(
    session: &mut EditorSession,
    layout: &rocx_layout::DocumentLayout,
) -> Result<PaintOptions, AndroidFfiError> {
    let selection_rects = session.selection_rects()?;
    let redaction_rects = resolve_redaction_rects_for_layout(
        layout,
        session.package().main_part_id(),
        session.redaction_marks(),
    );
    let mut opts = PaintOptions {
        include_proofing_squiggles: true,
        include_selection_highlights: selection_rects,
        markup_mode: session.markup_mode(),
        show_comment_highlights: session.markup_filter().show_comments,
        active_comment_id: session.active_comment_id().map(ToOwned::to_owned),
        dark_canvas: session.dark_canvas(),
        redaction_rects,
        ..PaintOptions::default()
    };
    session.apply_sandbox_media_to_paint_options(&mut opts);
    Ok(opts)
}

fn build_tile_key(page_index: usize, content_hash: u64, req: &AndroidTileRequest) -> TileKey {
    // Mix exact tile origin and size into content_hash so non-grid-aligned or resized
    // requests never collide in RgbaTileCache while AndroidTileResult keeps the page hash.
    let mut mixed = content_hash ^ 0x9e37_79b9_7f4a_7c15;
    for word in [
        u64::from(req.origin_x_px),
        u64::from(req.origin_y_px),
        u64::from(req.width_px),
        u64::from(req.height_px),
    ] {
        mixed = mixed.wrapping_mul(0x0100_0000_01b3) ^ word;
    }
    let scale_key_milli = (req.scale_factor * 1000.0).round().clamp(1.0, f64::from(u32::MAX)) as u32;
    let col = u16::try_from(req.origin_x_px / req.width_px.max(1)).unwrap_or(u16::MAX);
    let row = u16::try_from(req.origin_y_px / req.height_px.max(1)).unwrap_or(u16::MAX);
    TileKey {
        page_index,
        content_hash: mixed,
        scale_key_milli,
        col,
        row,
        clip_y_band_px: (req.origin_y_px, req.origin_y_px.saturating_add(req.height_px)),
    }
}

fn view_mode_to_str(mode: DocumentViewMode) -> &'static str {
    match mode {
        DocumentViewMode::PrintLayout => "print_layout",
        DocumentViewMode::WebLayout => "web_layout",
        DocumentViewMode::Draft => "draft",
        DocumentViewMode::Outline => "outline",
        DocumentViewMode::ReadMode => "read_mode",
        DocumentViewMode::PrintPreview => "print_preview",
    }
}

fn parse_view_mode(raw: &str) -> Result<DocumentViewMode, AndroidFfiError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "print_layout" | "printlayout" | "print" => Ok(DocumentViewMode::PrintLayout),
        "web_layout" | "weblayout" | "web" => Ok(DocumentViewMode::WebLayout),
        "draft" => Ok(DocumentViewMode::Draft),
        "outline" => Ok(DocumentViewMode::Outline),
        "read_mode" | "readmode" | "read" => Ok(DocumentViewMode::ReadMode),
        "print_preview" | "printpreview" => Ok(DocumentViewMode::PrintPreview),
        other => Err(AndroidFfiError::invalid_input(format!(
            "unsupported view mode `{other}`"
        ))),
    }
}

fn parse_format_id(raw: &str) -> Result<FormatId, AndroidFfiError> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let trimmed = trimmed.strip_prefix('.').unwrap_or(&trimmed);
    match trimmed {
        "" => Err(AndroidFfiError::invalid_input("format_id must not be empty")),
        "docx" => Ok(FormatId::Docx),
        "dotx" => Ok(FormatId::Dotx),
        "docm" => Ok(FormatId::Docm),
        "dotm" => Ok(FormatId::Dotm),
        "doc" => Ok(FormatId::Doc),
        "odt" => Ok(FormatId::Odt),
        "fodt" => Ok(FormatId::Fodt),
        "md" | "markdown" => Ok(FormatId::Markdown),
        "pdf" => Ok(FormatId::Pdf),
        "rtf" => Ok(FormatId::Rtf),
        "txt" | "plain_text" | "plaintext" => Ok(FormatId::PlainText),
        "html" | "htm" => Ok(FormatId::Html),
        "epub" => Ok(FormatId::Epub),
        "wpd" => Ok(FormatId::Wpd),
        "hwpx" => Ok(FormatId::Hwpx),
        other => Ok(FormatId::Custom(StdArc::from(other))),
    }
}

#[cfg(test)]
mod tests {
    use rocx_commands::{EditorSession, SessionConfig};
    use rocx_contracts::DocumentViewMode;
    use rocx_io::FormatId;

    use super::{
        AndroidDocumentHandle, AndroidTileRequest, parse_format_id, parse_view_mode,
        view_mode_to_str,
    };
    use crate::error::AndroidFfiError;

    #[test]
    fn parses_and_formats_view_modes_and_format_ids() {
        for (raw, expected) in [
            ("print_layout", DocumentViewMode::PrintLayout),
            ("PrintLayout", DocumentViewMode::PrintLayout),
            ("web_layout", DocumentViewMode::WebLayout),
            ("draft", DocumentViewMode::Draft),
            ("outline", DocumentViewMode::Outline),
            ("read_mode", DocumentViewMode::ReadMode),
            ("print_preview", DocumentViewMode::PrintPreview),
        ] {
            assert_eq!(parse_view_mode(raw).expect("valid mode"), expected);
        }
        assert!(parse_view_mode("invalid").is_err());

        assert_eq!(view_mode_to_str(DocumentViewMode::PrintLayout), "print_layout");
        assert_eq!(view_mode_to_str(DocumentViewMode::WebLayout), "web_layout");
        assert_eq!(view_mode_to_str(DocumentViewMode::Draft), "draft");
        assert_eq!(view_mode_to_str(DocumentViewMode::Outline), "outline");
        assert_eq!(view_mode_to_str(DocumentViewMode::ReadMode), "read_mode");
        assert_eq!(view_mode_to_str(DocumentViewMode::PrintPreview), "print_preview");

        for (raw, expected) in [
            (".docx", FormatId::Docx),
            ("dotx", FormatId::Dotx),
            ("doc", FormatId::Doc),
            ("odt", FormatId::Odt),
            ("fodt", FormatId::Fodt),
            ("md", FormatId::Markdown),
            ("pdf", FormatId::Pdf),
            ("rtf", FormatId::Rtf),
            ("txt", FormatId::PlainText),
            ("html", FormatId::Html),
            ("epub", FormatId::Epub),
            ("wpd", FormatId::Wpd),
            ("hwpx", FormatId::Hwpx),
        ] {
            assert_eq!(parse_format_id(raw).expect("valid format"), expected);
        }
        assert!(matches!(
            parse_format_id("customfmt").expect("custom format"),
            FormatId::Custom(_)
        ));
        assert!(parse_format_id("  ").is_err());
    }

    #[test]
    fn document_handle_rejects_invalid_inputs_cleanly() {
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let handle = AndroidDocumentHandle::new(session);

        assert!(matches!(
            handle.set_viewport_width_pt(Some(f64::NAN)),
            Err(AndroidFfiError::InvalidInput { .. })
        ));
        assert!(matches!(
            handle.set_viewport_width_pt(Some(-10.0)),
            Err(AndroidFfiError::InvalidInput { .. })
        ));
        assert!(matches!(
            handle.execute_command("not valid!".to_owned(), "{}".to_owned()),
            Err(AndroidFfiError::InvalidInput { .. })
        ));
        assert!(matches!(
            handle.execute_command("edit.insertText".to_owned(), "{bad-json".to_owned()),
            Err(AndroidFfiError::InvalidInput { .. })
        ));
        assert!(
            handle
                .execute_command("edit.undo".to_owned(), String::new())
                .is_ok()
        );
        assert!(matches!(
            handle.render_tile_rgba(AndroidTileRequest {
                page_index: 0,
                scale_factor: 0.0,
                origin_x_px: 0,
                origin_y_px: 0,
                width_px: 64,
                height_px: 64,
            }),
            Err(AndroidFfiError::InvalidInput { .. })
        ));
        assert!(matches!(
            handle.render_tile_rgba(AndroidTileRequest {
                page_index: 0,
                scale_factor: 1.0,
                origin_x_px: 0,
                origin_y_px: 0,
                width_px: 0,
                height_px: 64,
            }),
            Err(AndroidFfiError::InvalidInput { .. })
        ));
        assert!(matches!(
            handle.render_tile_rgba(AndroidTileRequest {
                page_index: 99,
                scale_factor: 1.0,
                origin_x_px: 0,
                origin_y_px: 0,
                width_px: 64,
                height_px: 64,
            }),
            Err(AndroidFfiError::InvalidInput { .. })
        ));
        assert!(matches!(
            handle.hit_test(0, f64::INFINITY, 10.0),
            Err(AndroidFfiError::InvalidInput { .. })
        ));
        assert!(matches!(
            handle.flush_recovery_draft("  ".to_owned()),
            Err(AndroidFfiError::InvalidInput { .. })
        ));
    }
}
