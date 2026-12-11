#![forbid(unsafe_code)]

//! Milestone 5 end-to-end desktop integration suite covering dual-chrome authoring,
//! `.dotx` / lossy PDF & Markdown `CALL-4` workflows, multi-instance recovery + loopback
//! TCP control server confinement, and zero-panic hostile desktop adapter boundaries.

use std::collections::BTreeSet;
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use gpui_kit::{Keystroke, Modifiers};
use rocx::chrome_router::{
    ChromeActivationResult, HostChromeRouter, HostRequestedAction, NoopChromeCallbacks,
};
use rocx::cli::{CliArgs, parse_cli_args};
use rocx::control_bridge::ControlBridge;
use rocx::keymap_bridge::{KeyDispatch, translate_keystroke};
use rocx::native_io::{
    NativeIoError, OsClipboardBackend, execute_export, execute_insert_image, execute_open_file,
    execute_save_as, paste_from_backend, png_to_rgba_image, rgba_image_to_png, sync_copy_or_cut,
};
use rocx::profile::{
    DesktopSettings, OpenAction, ProfilePaths, ProfilePathsDesktopExt as _, load_startup_session,
    open_document_session,
};
use rocx::recovery_bridge::{
    clear_active_recovery_on_discard, restore_draft_as_untitled_in_sandbox,
    scan_recoverable_drafts_in_sandbox,
};
use rocx::state::DocumentWindowState;
use rocx::tile_cache::{
    PagePaintCache, TileCache, TileConversionError, TileKey, effective_raster_scale,
    plan_visible_tiles, rgba_tile_into_render_image, rgba_to_bgra_in_place, scale_key_milli,
};
use rocx::ui::canvas::DocumentViewportGeometry;
use rocx::ui::dialogs::print_dialog::{
    ImpositionChoice, PrintDialogState, SheetSizeChoice, rasterize_print_preview_sheet,
};
use rocx_commands::{
    ChromeMode, ClipboardPayload, CommandError, CommandRequest, ControlClient, DocumentSelection,
    EditorSession, KeyPlatform, PasteMode, PathSandbox, SessionConfig,
};
use rocx_contracts::{CommandId, NodeId, ResourceLimits};
use rocx_i18n::{Locale, TextDirection, catalog};
use rocx_layout::CaretPosition;
use rocx_paint_ir::Rgba8;
use rocx_paint_ir::painter::PaintOptions;
use rocx_print::{PrintError, build_print_pdf, sanitize_job_title};
use rocx_recovery::{DocumentId, RecoveryConfig, RecoveryStore, RecoveryWorker};
use rocx_render::{FontRegistryGlyphProvider, RgbaTile, rasterize_page_tile};
use rocx_store::{
    NodeKind, OoxmlElement, OoxmlPackage, PackageKind, PrefixTag, StoryScope, StyleDefinition,
    StyleKind, StyleOp, TemplateUpdateOutcome, TreePackageStore, XmlNamespace,
    canonical_ooxml_fingerprint, embedded_default_normal_dotx, ensure_settings_part, get_style,
    semantic_digest, upsert_settings_element, validate_package_invariants,
};
use serde_json::{Value, json};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("rocx-m5-it-{prefix}-{}-{seq}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp integration dir");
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

#[derive(Default)]
struct RecordingHostCallbacks {
    host_actions: Vec<(&'static str, HostRequestedAction)>,
}

impl rocx::chrome_router::ChromeHostCallbacks for RecordingHostCallbacks {
    fn on_host_action(&mut self, slot_id: &'static str, action: HostRequestedAction) {
        self.host_actions.push((slot_id, action));
    }
}

#[derive(Default)]
struct MemoryClipboard {
    payload: ClipboardPayload,
    fail_reads: bool,
    fail_writes: bool,
}

impl OsClipboardBackend for MemoryClipboard {
    fn read_payload(&mut self) -> Result<ClipboardPayload, NativeIoError> {
        if self.fail_reads {
            return Err(NativeIoError::ClipboardUnavailable(
                "simulated OS clipboard read error".to_owned(),
            ));
        }
        Ok(self.payload.clone())
    }

    fn write_payload(&mut self, payload: &ClipboardPayload) -> Result<(), NativeIoError> {
        if self.fail_writes {
            return Err(NativeIoError::ClipboardUnavailable(
                "simulated OS clipboard write error".to_owned(),
            ));
        }
        self.payload = payload.clone();
        Ok(())
    }
}

fn cmd(id: &str) -> CommandId {
    CommandId::new(id).expect("valid CommandId")
}

fn exec(session: &mut EditorSession, id: &str, params: Value) {
    session
        .execute_command(CommandRequest::new(cmd(id), params))
        .unwrap_or_else(|err| panic!("command `{id}` failed: {err}"));
}

fn assert_dual_chrome_projection_parity(state: &DocumentWindowState) {
    let ribbon_tabs = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
    let classic_menus = HostChromeRouter::project_classic_menus(&state.session, &state.chrome);
    let classic_toolbars =
        HostChromeRouter::project_classic_toolbars(&state.session, &state.chrome);
    assert!(!ribbon_tabs.is_empty());
    assert!(!classic_menus.is_empty());
    assert!(!classic_toolbars.is_empty());

    let mut ribbon_slots = std::collections::BTreeMap::new();
    for tab in ribbon_tabs {
        for group in tab.groups {
            for slot in group.slots {
                ribbon_slots.insert(slot.descriptor.id, slot.state);
            }
        }
    }
    let mut overlap = 0usize;
    for tb in classic_toolbars {
        for slot in tb.slots {
            if let Some(rib) = ribbon_slots.get(slot.descriptor.id) {
                assert_eq!(
                    rib, &slot.state,
                    "slot `{}` parity mismatch",
                    slot.descriptor.id
                );
                overlap += 1;
            }
        }
    }
    assert!(overlap >= 25);
}

fn create_sample_png_bytes(width: usize, height: usize) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let r = u8::try_from((x * 37) % 255).unwrap_or(0);
            let g = u8::try_from((y * 53) % 255).unwrap_or(0);
            rgba.extend_from_slice(&[r, g, 180, 255]);
        }
    }
    rgba_image_to_png(width, height, &rgba).expect("encode valid sample PNG")
}

fn create_styled_dotx(path: &Path, style_id: &str, style_name: &str) {
    let mut store = TreePackageStore::new(embedded_default_normal_dotx());
    let mut def = StyleDefinition::new(StyleKind::Paragraph, style_id, style_name);
    def.based_on = Some("Normal".to_owned());
    store
        .apply_style_op(StyleOp::CreateStyle(def))
        .expect("create custom template style");
    let bytes = store.package().to_bytes().expect("serialize .dotx");
    fs::write(path, bytes).expect("write .dotx template");
}

fn author_dual_chrome_content(root_dir: &Path, state: &mut DocumentWindowState) {
    assert_eq!(state.session.chrome_mode(), ChromeMode::ModernRibbon);
    assert_dual_chrome_projection_parity(state);

    let mut cb = NoopChromeCallbacks;
    assert!(matches!(
        HostChromeRouter::activate_slot(
            state,
            "view.chrome_mode",
            Some(json!({ "mode": "classic" })),
            &mut cb,
        ),
        ChromeActivationResult::Executed { .. }
    ));
    assert_eq!(state.chrome.chrome_mode, ChromeMode::ClassicMenus);
    assert_eq!(state.session.chrome_mode(), ChromeMode::ClassicMenus);
    assert_dual_chrome_projection_parity(state);

    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": "Hello 🚀 Desk" }),
    );
    let p0 = state.session.store().body().index().paragraphs()[0];
    let part_id = state.session.package().main_part_id().clone();
    state
        .session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 5,
                },
            )
            .expect("valid range selection"),
        )
        .expect("select Hello");

    assert!(matches!(
        HostChromeRouter::activate_slot(state, "text.bold", None, &mut cb),
        ChromeActivationResult::Executed { .. }
    ));
    assert!(matches!(
        HostChromeRouter::activate_slot(state, "text.italic", None, &mut cb),
        ChromeActivationResult::Executed { .. }
    ));
    exec(
        &mut state.session,
        "text.fontFamily",
        json!({ "family": "Calibri" }),
    );
    exec(&mut state.session, "text.fontSize", json!({ "pt": 14.0 }));
    exec(
        &mut state.session,
        "paragraph.align",
        json!({ "align": "center" }),
    );
    exec(
        &mut state.session,
        "paragraph.tabs",
        json!({
            "stops": [{ "positionTwips": 1440, "alignment": "center", "leader": "dot" }],
            "inForcePositionsTwips": []
        }),
    );

    exec(&mut state.session, "edit.splitParagraph", json!({}));
    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": "Styled Heading Body" }),
    );
    exec(
        &mut state.session,
        "style.create",
        json!({
            "styleId": "M5Heading",
            "name": "M5 Heading",
            "kind": "paragraph",
            "basedOn": "Normal"
        }),
    );
    exec(
        &mut state.session,
        "style.modify",
        json!({
            "styleId": "M5Heading",
            "rPr": [{ "local_name": "b", "attributes": {} }]
        }),
    );
    exec(
        &mut state.session,
        "style.apply",
        json!({ "styleId": "M5Heading" }),
    );
    exec(
        &mut state.session,
        "style.create",
        json!({ "styleId": "M5Grid", "name": "M5 Grid", "kind": "table" }),
    );
    exec(
        &mut state.session,
        "style.modifyTableStyle",
        json!({ "styleId": "M5Grid", "rowBandSize": 2, "cellFillHex": "DDEBF7" }),
    );
    exec(
        &mut state.session,
        "table.insert",
        json!({ "rows": 2, "cols": 2, "insertAfter": true }),
    );
    let p1 = state.session.ordered_selection().start.paragraph_id;
    state
        .session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p1,
                utf16_offset: 0,
            },
        ))
        .expect("restore body caret");

    let png_path = root_dir.join("sample.png");
    fs::write(&png_path, create_sample_png_bytes(8, 8)).expect("write sample PNG");
    execute_insert_image(state, &png_path).expect("insert inline PNG");
    exec(
        &mut state.session,
        "insert.headerFooter",
        json!({ "kind": "header", "type": "default", "action": "create" }),
    );
    exec(&mut state.session, "insert.footnote", json!({}));

    // Switch back to Modern Ribbon and exercise Arabic RTL toggle.
    assert!(matches!(
        HostChromeRouter::activate_slot(
            state,
            "view.chrome_mode",
            Some(json!({ "mode": "modern" })),
            &mut cb,
        ),
        ChromeActivationResult::Executed { .. }
    ));
    assert_eq!(state.chrome.chrome_mode, ChromeMode::ModernRibbon);
    assert_dual_chrome_projection_parity(state);

    exec(
        &mut state.session,
        "view.set_locale",
        json!({ "locale": "ar" }),
    );
    assert_eq!(state.session.direction(), TextDirection::Rtl);
    exec(
        &mut state.session,
        "view.set_locale",
        json!({ "locale": "en" }),
    );
    assert_eq!(state.session.direction(), TextDirection::Ltr);
}

fn verify_layout_tile_and_print(
    state: &mut DocumentWindowState,
    paint_opts: &PaintOptions,
) -> (rocx_render::TileRequest, RgbaTile) {
    let layout = state
        .session
        .ensure_layout()
        .expect("layout succeeds")
        .clone();
    assert!(!layout.pages.is_empty());

    let mut paint_cache = PagePaintCache::default();
    let rev = state.session.snapshot().revision;
    paint_cache
        .ensure_painted(
            rev,
            &layout,
            state.session.package(),
            state.session.fonts(),
            paint_opts,
        )
        .expect("paint cache succeeds");
    let (page0_list, _) = paint_cache.page(0).expect("page 0 display list");
    let geom = DocumentViewportGeometry::from_layout(&layout, 960.0, 1.0, 1.5);
    let scheduled = plan_visible_tiles(
        &geom.planner_pages(),
        paint_cache.page_hashes(),
        (0.0, 0.0, 960.0, 800.0),
        1.0,
        1.5,
    );
    assert!(!scheduled.is_empty());

    let mut tile_cache = TileCache::default();
    let tile_img = tile_cache
        .rasterize_sync_if_missing(&page0_list, &scheduled[0], state.session.fonts())
        .expect("tile rasterizes into RenderImage");
    let tile_img_repeat = tile_cache
        .rasterize_sync_if_missing(&page0_list, &scheduled[0], state.session.fonts())
        .expect("repeated lookup returns cached RenderImage");
    assert!(Arc::ptr_eq(&tile_img, &tile_img_repeat));
    assert!(tile_img.size(0).width.0 > 0 && tile_img.size(0).height.0 > 0);

    let baseline_tile = rasterize_page_tile(
        &page0_list,
        &scheduled[0].request,
        &FontRegistryGlyphProvider(state.session.fonts()),
    )
    .expect("deterministic baseline tile raster");

    let mut print_state = PrintDialogState::from_session(&mut state.session, catalog(Locale::En));
    print_state.imposition = ImpositionChoice::NUp2;
    print_state.sheet_size = SheetSizeChoice::LETTER;
    print_state.rebuild_plan_and_imposed(catalog(Locale::En));
    assert!(print_state.validation_error.is_none());
    assert!(print_state.imposed_sheet_count() >= 1);
    assert!(
        rasterize_print_preview_sheet(&print_state.imposed_pages[0], state.session.fonts())
            .is_some()
    );
    let print_cfg = print_state
        .build_pipeline_config(catalog(Locale::En))
        .expect("valid print pipeline config");
    let pdf_bytes = build_print_pdf(&print_state.source_pages, state.session.fonts(), &print_cfg)
        .expect("build imposed print PDF");
    assert!(pdf_bytes.starts_with(b"%PDF-"));
    (scheduled[0].request, baseline_tile)
}

fn verify_exports_save_and_reopen_d9_d12(
    root_dir: &Path,
    profile: ProfilePaths,
    settings: DesktopSettings,
    state: &mut DocumentWindowState,
    paint_opts: &PaintOptions,
    baseline: (rocx_render::TileRequest, RgbaTile),
) {
    let exported_md = root_dir.join("authored-roundtrip.md");
    let exported_pdf = root_dir.join("authored-roundtrip.pdf");
    execute_export(state, &exported_md, "md").expect("export .md");
    execute_export(state, &exported_pdf, "pdf").expect("export .pdf");
    assert!(
        fs::read_to_string(&exported_md)
            .expect("read exported .md")
            .contains("Styled Heading Body")
    );
    assert!(
        fs::read(&exported_pdf)
            .expect("read exported .pdf")
            .starts_with(b"%PDF-")
    );

    let saved_docx = root_dir.join("authored-roundtrip.docx");
    execute_save_as(state, &saved_docx, false).expect("save .docx");
    let saved_bytes = fs::read(&saved_docx).expect("read saved .docx");
    let (reopened_pkg, _) =
        OoxmlPackage::from_bytes(&saved_bytes, &ResourceLimits::DEFAULT).expect("parse saved");
    validate_package_invariants(&reopened_pkg).expect("reopened package invariants pass");

    assert_eq!(
        canonical_ooxml_fingerprint(state.session.package().main_part()),
        canonical_ooxml_fingerprint(reopened_pkg.main_part()),
        "D9 main part fingerprint match"
    );
    assert_eq!(
        semantic_digest(state.session.package()),
        semantic_digest(&reopened_pkg),
        "D12 semantic digest match"
    );

    let mut reopen_state = DocumentWindowState::from_startup(
        load_startup_session(&CliArgs::default(), &profile, &settings)
            .expect("second session")
            .session,
        profile,
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    execute_open_file(&mut reopen_state, &saved_docx).expect("reopen saved docx");
    assert!(!reopen_state.session.requires_save_as());
    assert!(get_style(reopen_state.session.package(), "M5Heading").is_some());
    assert!(get_style(reopen_state.session.package(), "M5Grid").is_some());

    let reopen_layout = reopen_state
        .session
        .ensure_layout()
        .expect("reopen layout")
        .clone();
    let mut reopen_paint = PagePaintCache::default();
    reopen_paint
        .ensure_painted(
            reopen_state.session.snapshot().revision,
            &reopen_layout,
            reopen_state.session.package(),
            reopen_state.session.fonts(),
            paint_opts,
        )
        .expect("reopen paint");
    let (reopen_page0, _) = reopen_paint.page(0).expect("reopen page 0");
    let (tile_req, baseline_tile) = baseline;
    let post_reopen_tile = rasterize_page_tile(
        &reopen_page0,
        &tile_req,
        &FontRegistryGlyphProvider(reopen_state.session.fonts()),
    )
    .expect("reopen tile raster");
    assert_eq!(
        baseline_tile.pixels, post_reopen_tile.pixels,
        "reopened .docx page 0 raster pixels must match pre-save deterministically"
    );
}

#[test]
fn dual_chrome_end_to_end_authoring_round_trip_d9_d12() {
    let root = TempDirGuard::new("d9-d12");
    let profile = ProfilePaths::from_root(root.path().join("profile"));
    let settings = profile.ensure_initialized().expect("init profile");

    let startup = load_startup_session(&CliArgs::default(), &profile, &settings)
        .expect("load startup session");
    let mut state = DocumentWindowState::from_startup(
        startup.session,
        profile.clone(),
        settings.clone(),
        startup.template_update,
        startup.sandbox_active,
    );
    let paint_opts = PaintOptions {
        include_proofing_squiggles: true,
        include_selection_highlights: Vec::new(),
        paper_color: Rgba8::WHITE,
        ..PaintOptions::default()
    };

    author_dual_chrome_content(root.path(), &mut state);
    let baseline = verify_layout_tile_and_print(&mut state, &paint_opts);
    verify_exports_save_and_reopen_d9_d12(
        root.path(),
        profile,
        settings,
        &mut state,
        &paint_opts,
        baseline,
    );
}

fn verify_lossy_exports_and_save_as_guard(root_dir: &Path, state: &mut DocumentWindowState) {
    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": "Lossy export verification body" }),
    );
    let md_path = root_dir.join("exported.md");
    let odt_path = root_dir.join("exported.odt");
    let pdf_path = root_dir.join("exported.pdf");
    let mut export_cb = RecordingHostCallbacks::default();
    assert!(matches!(
        HostChromeRouter::activate_slot(state, "file.exportOdt", None, &mut export_cb),
        ChromeActivationResult::HostActionRequested {
            slot_id: "file.exportOdt",
            action: HostRequestedAction::ExportOdt,
        }
    ));
    execute_export(state, &md_path, "md").expect("export markdown");
    execute_export(state, &odt_path, "odt").expect("export odt");
    execute_export(state, &pdf_path, "pdf").expect("export pdf");
    assert!(md_path.exists() && fs::metadata(&md_path).unwrap().len() > 0);
    assert!(odt_path.exists() && fs::metadata(&odt_path).unwrap().len() > 0);
    assert!(pdf_path.exists() && fs::metadata(&pdf_path).unwrap().len() > 0);

    // Lossy PDF import requires Save As (.docx) before overwriting.
    execute_open_file(state, &pdf_path).expect("open lossy pdf import");
    assert!(state.session.lifecycle().lossy_source);
    assert!(state.session.requires_save_as());

    let mut cb = RecordingHostCallbacks::default();
    let res = HostChromeRouter::activate_slot(state, "file.save", None, &mut cb);
    assert!(matches!(
        res,
        ChromeActivationResult::HostActionRequested {
            slot_id: "file.save",
            action: HostRequestedAction::SaveAs
        }
    ));
    assert_eq!(cb.host_actions.len(), 1);

    let direct_err = state
        .session
        .execute_command(CommandRequest::new(cmd("file.save"), json!({})))
        .expect_err("raw file.save must refuse lossy import");
    assert!(matches!(direct_err, CommandError::Rejected(_)));

    let saved_out = root_dir.join("from-pdf.docx");
    execute_save_as(state, &saved_out, false).expect("Save As .docx clears lossy lock");
    assert!(!state.session.requires_save_as());
    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": "!" }),
    );
    exec(&mut state.session, "file.save", json!({}));

    verify_native_markdown_roundtrip_in_desktop(state, &md_path);
    verify_native_odt_roundtrip_in_desktop(root_dir, state, &odt_path);
}

fn verify_native_markdown_roundtrip_in_desktop(state: &mut DocumentWindowState, md_path: &Path) {
    execute_open_file(state, md_path).expect("open native md");
    assert!(!state.session.lifecycle().lossy_source);
    assert!(!state.session.requires_save_as());
    assert_eq!(
        state.session.lifecycle().opened_format,
        rocx_io::FormatId::Markdown
    );

    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": "!" }),
    );
    assert!(
        !state.stage_markdown_save_if_lossy(rocx::state::MarkdownSaveMode::DirectSave),
        "clean Markdown edit should save without prompt"
    );
    let clean_outcome =
        rocx::native_io::execute_save_direct_detailed(state).expect("clean direct md save");
    assert!(!clean_outcome.synced_from_markdown);
    assert!(clean_outcome.stripped_categories.is_empty());

    exec(&mut state.session, "edit.selectAll", json!({}));
    exec(
        &mut state.session,
        "text.color",
        json!({ "color": "#CC0000" }),
    );
    assert!(state.stage_markdown_save_if_lossy(rocx::state::MarkdownSaveMode::DirectSave));
    assert_eq!(
        state.chrome.active_dialog,
        rocx::state::ActiveDialog::MarkdownSaveLossPrompt
    );
    assert!(
        state
            .pending_markdown_save
            .as_ref()
            .expect("pending markdown save")
            .categories
            .contains(&rocx_commands::MarkdownLossCategory::ColorsAndHighlighting)
    );

    state.cancel_pending_markdown_save();
    let stripped_outcome =
        rocx::native_io::execute_save_direct_detailed(state).expect("stripped direct md save");
    assert!(stripped_outcome.synced_from_markdown);
    assert!(!stripped_outcome.stripped_categories.is_empty());
    assert!(
        !state
            .session
            .inspect_markdown_save_loss()
            .has_unsupported_formatting()
    );
    assert_eq!(
        state.session.lifecycle().opened_format,
        rocx_io::FormatId::Markdown
    );
}

fn verify_native_odt_roundtrip_in_desktop(
    root_dir: &Path,
    state: &mut DocumentWindowState,
    odt_path: &Path,
) {
    execute_open_file(state, odt_path).expect("open native odt");
    assert!(!state.session.lifecycle().lossy_source);
    assert!(!state.session.requires_save_as());
    assert_eq!(
        state.session.lifecycle().opened_format,
        rocx_io::FormatId::Odt
    );
    let default_target =
        rocx::native_io::default_save_target_for_session(&state.session, &state.profile, false);
    assert_eq!(
        default_target.kind,
        rocx::native_io::FileDialogKind::SaveAsOdt
    );
    assert!(default_target.file_name.ends_with(".odt"));

    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": "!" }),
    );
    assert!(
        !state.stage_odt_save_if_lossy(rocx::state::OdtSaveMode::DirectSave),
        "clean ODT edit should save without prompt"
    );
    let clean_outcome =
        rocx::native_io::execute_save_direct_detailed(state).expect("clean direct odt save");
    assert!(!clean_outcome.synced_from_odt);
    assert!(!clean_outcome.synced_from_markdown);
    assert!(clean_outcome.stripped_categories.is_empty());

    exec(
        &mut state.session,
        "insert.equation",
        json!({ "linearText": "a+b=c" }),
    );
    assert!(state.stage_odt_save_if_lossy(rocx::state::OdtSaveMode::DirectSave));
    assert_eq!(
        state.chrome.active_dialog,
        rocx::state::ActiveDialog::OdtSaveLossPrompt
    );
    assert!(
        state
            .pending_odt_save
            .as_ref()
            .expect("pending odt save")
            .categories
            .contains(&rocx_commands::OdtLossCategory::MathEquations)
    );

    state.cancel_pending_odt_save();
    let stripped_outcome =
        rocx::native_io::execute_save_direct_detailed(state).expect("stripped direct odt save");
    assert!(stripped_outcome.synced_from_odt);
    assert!(!stripped_outcome.synced_from_markdown);
    assert!(
        stripped_outcome
            .stripped_categories
            .contains(&"mathEquations".to_owned())
    );
    assert!(
        !state
            .session
            .inspect_odt_save_loss()
            .has_unsupported_formatting()
    );
    assert_eq!(
        state.session.lifecycle().opened_format,
        rocx_io::FormatId::Odt
    );

    let disk_odt_bytes = fs::read(odt_path).expect("read stripped odt");
    let reimported = rocx_io::FormatRegistry::with_builtin_codecs()
        .import_with_auto_detect(
            &disk_odt_bytes,
            Some("odt"),
            None,
            &rocx_io::ImportOptions::default(),
        )
        .expect("reimport stripped odt");
    assert_eq!(
        canonical_ooxml_fingerprint(state.session.package().main_part()),
        canonical_ooxml_fingerprint(reimported.package.main_part()),
        "live session main part must match stripped on-disk .odt"
    );
    assert_eq!(
        semantic_digest(state.session.package()),
        semantic_digest(&reimported.package),
        "live session semantic digest must match stripped on-disk .odt"
    );

    verify_odt_keep_standard_docx(root_dir, state, odt_path);
}

fn verify_odt_keep_standard_docx(
    root_dir: &Path,
    state: &mut DocumentWindowState,
    odt_path: &Path,
) {
    // Keep-Standard `.docx`: open `.odt`, save as `.docx`, confirm zero ODF parts in output ZIP.
    execute_open_file(state, odt_path).expect("reopen native odt before Keep-Standard save");
    let docx_out = root_dir.join("keep-standard-from-odt.docx");
    let docx_outcome = rocx::native_io::execute_save_as_detailed(state, &docx_out, false)
        .expect("Keep-Standard Save As .docx");
    assert!(!docx_outcome.synced_from_odt);
    assert_eq!(
        state.session.lifecycle().opened_format,
        rocx_io::FormatId::Docx
    );
    assert!(!state.session.requires_save_as());

    let docx_bytes = fs::read(&docx_out).expect("read Keep-Standard .docx");
    let docx_zip = rocx_store::read_zip_bounded(&docx_bytes, &ResourceLimits::DEFAULT)
        .expect("parse Keep-Standard .docx zip");
    assert!(docx_zip.get("word/document.xml").is_some());
    assert!(docx_zip.get("[Content_Types].xml").is_some());
    for odf_part in [
        "mimetype",
        "content.xml",
        "styles.xml",
        "meta.xml",
        "settings.xml",
        "META-INF/manifest.xml",
        "manifest.rdf",
    ] {
        assert!(
            docx_zip.get(odf_part).is_none(),
            "unexpected ODF part `{odf_part}` in Keep-Standard .docx"
        );
    }
    assert!(
        !docx_zip
            .entries
            .iter()
            .any(|e| e.key.starts_with("meta-inf/") || e.key.starts_with("configurations2/")),
        "unexpected ODF metadata directory in Keep-Standard .docx"
    );
}

fn verify_tracked_revisions_slots(root_dir: &Path, state: &mut DocumentWindowState) {
    let mut tracked_pkg = state.session.package().clone();
    ensure_settings_part(&mut tracked_pkg).expect("ensure settings part");
    let track_elem = OoxmlElement {
        id: NodeId(0),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("trackRevisions"),
        meta: None,
        attributes: Box::new([]),
        children: Box::new([]),
    };
    upsert_settings_element(&mut tracked_pkg, "trackRevisions", Some(track_elem))
        .expect("insert trackRevisions");
    let tracked_path = root_dir.join("tracked-changes.docx");
    fs::write(
        &tracked_path,
        tracked_pkg.to_bytes().expect("serialize tracked docx"),
    )
    .expect("write tracked docx");
    execute_open_file(state, &tracked_path).expect("open tracked docx");
    let en_page_break_reason =
        HostChromeRouter::slot_state(&state.session, &state.chrome, "insert.pageBreak")
            .disabled_reason;
    assert!(!en_page_break_reason.is_empty());
    exec(&mut state.session, "edit.selectAll", json!({}));

    let mut noop_cb = NoopChromeCallbacks;
    for mode in ["modern", "classic"] {
        assert!(matches!(
            HostChromeRouter::activate_slot(
                state,
                "view.chrome_mode",
                Some(json!({ "mode": mode })),
                &mut noop_cb,
            ),
            ChromeActivationResult::Executed { .. }
        ));
        for enabled_slot in ["text.bold", "edit.cut", "edit.paste"] {
            let st = HostChromeRouter::slot_state(&state.session, &state.chrome, enabled_slot);
            assert!(
                st.enabled,
                "`{enabled_slot}` must enable under `{mode}` with tracked authoring"
            );
        }
        assert!(matches!(
            HostChromeRouter::activate_slot(state, "text.bold", None, &mut noop_cb),
            ChromeActivationResult::Executed { .. }
        ));
        for blocked_slot in ["insert.pageBreak", "table.insertRowBelow", "image.delete"] {
            let st = HostChromeRouter::slot_state(&state.session, &state.chrome, blocked_slot);
            assert!(!st.enabled, "`{blocked_slot}` must disable under `{mode}`");
            assert_eq!(st.reason_key, Some("disabledReason.trackedOnly"));
            let act = HostChromeRouter::activate_slot(state, blocked_slot, None, &mut noop_cb);
            assert!(matches!(
                act,
                ChromeActivationResult::Disabled {
                    reason_key: "disabledReason.trackedOnly",
                    ..
                }
            ));
        }
        assert!(
            HostChromeRouter::slot_state(&state.session, &state.chrome, "view.chrome_mode").enabled
        );
    }

    exec(
        &mut state.session,
        "view.set_locale",
        json!({ "locale": "ar" }),
    );
    let ar_pb_state =
        HostChromeRouter::slot_state(&state.session, &state.chrome, "insert.pageBreak");
    assert_eq!(ar_pb_state.reason_key, Some("disabledReason.trackedOnly"));
    assert_ne!(ar_pb_state.disabled_reason, en_page_break_reason);
}

#[test]
fn dotx_template_and_lossy_pdf_md_call4_workflows() {
    let root = TempDirGuard::new("call4");
    let profile = ProfilePaths::from_root(root.path().join("profile"));
    let settings = profile.ensure_initialized().expect("init profile");

    let dotx_path = root.path().join("CorporateBrand.dotx");
    create_styled_dotx(&dotx_path, "BrandQuote", "Brand Quote");

    let cfg_new = SessionConfig {
        locale: settings.locale,
        ..SessionConfig::default()
    };
    let (new_doc_session, _) =
        open_document_session(&dotx_path, OpenAction::CliOpen, &profile, cfg_new)
            .expect("CLI open .dotx as new document");
    assert_eq!(
        new_doc_session.package().package_kind(),
        PackageKind::Document
    );
    assert!(new_doc_session.requires_save_as());
    assert!(new_doc_session.lifecycle().source_path.is_none());
    assert!(get_style(new_doc_session.package(), "BrandQuote").is_some());

    let (edit_tpl_session, _) = open_document_session(
        &dotx_path,
        OpenAction::EditTemplate,
        &profile,
        SessionConfig::default(),
    )
    .expect("edit-template opens .dotx directly");
    assert_eq!(
        edit_tpl_session.package().package_kind(),
        PackageKind::Template
    );
    assert!(!edit_tpl_session.requires_save_as());
    assert_eq!(
        edit_tpl_session.lifecycle().source_path.as_deref(),
        Some(dotx_path.as_path())
    );

    let mut state = DocumentWindowState::from_startup(
        new_doc_session,
        profile,
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    verify_lossy_exports_and_save_as_guard(root.path(), &mut state);
    verify_tracked_revisions_slots(root.path(), &mut state);
}

#[test]
fn multi_instance_recovery_and_loopback_control_server_integration() {
    let root = TempDirGuard::new("multi-ctrl");
    let recovery_dir = root.path().join("shared-recovery");
    let profile_dir = root.path().join("shared-profile");
    let read_root = root.path().join("ro");
    let write_root = root.path().join("rw");
    let outside_dir = root.path().join("forbidden");
    fs::create_dir_all(&recovery_dir).unwrap();
    fs::create_dir_all(&profile_dir).unwrap();
    fs::create_dir_all(&read_root).unwrap();
    fs::create_dir_all(&write_root).unwrap();
    fs::create_dir_all(&outside_dir).unwrap();

    // Seed an orphaned draft from crashed Instance A, while Instance B holds a live lock.
    let orphan_id = DocumentId::new("crashed-instance-a").unwrap();
    let mut crashed_pkg = OoxmlPackage::new_blank();
    let mut temp_session =
        EditorSession::from_package(crashed_pkg, None, SessionConfig::default()).unwrap();
    exec(
        &mut temp_session,
        "edit.insertText",
        json!({ "text": "Recovered Instance A text" }),
    );
    crashed_pkg = temp_session.package().clone();
    let seed_store = RecoveryStore::new(recovery_dir.clone(), RecoveryConfig::default()).unwrap();
    seed_store
        .write_snapshot(
            &orphan_id,
            RevisionIdRef::FIRST,
            &crashed_pkg,
            Some("AlphaCrash.docx"),
        )
        .expect("write orphan snapshot");

    // Live Instance B spawns RecoveryWorker with an active lock in the same recovery directory.
    let worker_b_store =
        RecoveryStore::new(recovery_dir.clone(), RecoveryConfig::default()).unwrap();
    let worker_b = RecoveryWorker::spawn(worker_b_store).expect("spawn worker B");
    let active_b_id = DocumentId::new("live-instance-b").unwrap();
    worker_b
        .handle()
        .register_document(active_b_id.clone(), Some("BetaLive.docx".to_owned()), true)
        .expect("register locked doc B");

    let sandbox = PathSandbox::confined(
        vec![read_root.clone(), recovery_dir.clone()],
        vec![write_root.clone(), recovery_dir.clone()],
    );
    let found = scan_recoverable_drafts_in_sandbox(&recovery_dir, &sandbox).expect("scan recovery");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].doc_id, orphan_id);

    let baseline = EditorSession::new_blank(SessionConfig {
        sandbox: sandbox.clone(),
        ..SessionConfig::default()
    })
    .unwrap();
    let (restored_a, _) = restore_draft_as_untitled_in_sandbox(
        &recovery_dir,
        &orphan_id,
        &baseline,
        Some(worker_b.handle()),
    )
    .expect("restore orphan A as untitled");
    assert!(restored_a.requires_save_as());
    assert!(restored_a.snapshot().word_count >= 4);

    // Start two concurrent loopback ControlBridge instances sharing `profile_dir` with distinct IDs.
    let mut session_1 = EditorSession::new_blank(SessionConfig {
        sandbox: sandbox.clone(),
        ..SessionConfig::default()
    })
    .unwrap();
    let mut session_2 = restored_a;

    let mut bridge_1 =
        ControlBridge::start(profile_dir.clone(), 0, "m5-inst-1".to_owned()).expect("bridge 1");
    let mut bridge_2 =
        ControlBridge::start(profile_dir.clone(), 0, "m5-inst-2".to_owned()).expect("bridge 2");
    assert_eq!(bridge_1.local_addr().ip(), Ipv4Addr::LOCALHOST);
    assert_eq!(bridge_2.local_addr().ip(), Ipv4Addr::LOCALHOST);
    assert_ne!(bridge_1.local_addr().port(), bridge_2.local_addr().port());
    assert!(bridge_1.key_path().exists());
    assert!(bridge_2.key_path().exists());
    let key_1_secret = fs::read_to_string(bridge_1.key_path()).expect("read bridge 1 key");
    let key_2_secret = fs::read_to_string(bridge_2.key_path()).expect("read bridge 2 key");
    assert!(!bridge_1.control_badge_text().contains(key_1_secret.trim()));
    assert!(!bridge_2.control_badge_text().contains(key_2_secret.trim()));

    let readable_doc = read_root.join("readable.docx");
    let outside_doc = outside_dir.join("outside-read.docx");
    let seed_doc_bytes = OoxmlPackage::new_blank().to_bytes().unwrap();
    fs::write(&readable_doc, &seed_doc_bytes).unwrap();
    fs::write(&outside_doc, &seed_doc_bytes).unwrap();

    let addr_1 = bridge_1.local_addr();
    let addr_2 = bridge_2.local_addr();
    let p_dir_1 = profile_dir.clone();
    let p_dir_2 = profile_dir.clone();
    let out_docx_1 = write_root.join("inst1-out.docx");
    let forbidden_docx = write_root.join("..").join("forbidden").join("escape.docx");
    let out_docx_1_client = out_docx_1.clone();
    let forbidden_docx_client = forbidden_docx.clone();
    let readable_doc_client = readable_doc.clone();
    let outside_doc_client = outside_doc.clone();

    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let done_ref = &done;
        let client_handle = scope.spawn(move || {
            let mut c1 = ControlClient::connect_from_profile(addr_1, &p_dir_1, "m5-inst-1")
                .expect("auth client 1");
            let mut c2 = ControlClient::connect_from_profile(addr_2, &p_dir_2, "m5-inst-2")
                .expect("auth client 2");

            c1.execute(CommandRequest::new(
                cmd("edit.insertText"),
                json!({ "text": "Instance one TCP write" }),
            ))
            .expect("c1 insert");
            c1.execute(CommandRequest::new(
                cmd("paragraph.tabs"),
                json!({
                    "stops": [{ "positionTwips": 2160, "alignment": "right", "leader": "hyphen" }],
                    "inForcePositionsTwips": []
                }),
            ))
            .expect("c1 paragraph.tabs");
            c1.execute(CommandRequest::new(
                cmd("style.create"),
                json!({
                    "styleId": "TcpStyle",
                    "name": "TCP Style",
                    "kind": "paragraph",
                    "basedOn": "Normal"
                }),
            ))
            .expect("c1 style.create");
            let found = c1
                .execute(CommandRequest::new(
                    cmd("doc.find"),
                    json!({ "query": "Instance" }),
                ))
                .expect("c1 doc.find");
            assert!(found.data["totalMatches"].as_u64().unwrap_or(0) >= 1);
            let wc = c1
                .execute(CommandRequest::new(cmd("doc.wordCount"), json!({})))
                .expect("c1 doc.wordCount");
            assert!(wc.data["words"].as_u64().unwrap_or(0) >= 4);

            c2.execute(CommandRequest::new(
                cmd("view.chrome_mode"),
                json!({ "mode": "classic" }),
            ))
            .expect("c2 switch classic");
            c2.execute(CommandRequest::new(
                cmd("view.set_locale"),
                json!({ "locale": "ar" }),
            ))
            .expect("c2 set_locale ar");

            // Sandbox confinement refuses traversal saveAs outside `write_root` and out-of-root file.open.
            let escaped = c1.execute(CommandRequest::new(
                cmd("file.saveAs"),
                json!({ "path": forbidden_docx_client.to_string_lossy(), "format": "docx" }),
            ));
            assert!(escaped.is_err(), "sandbox must reject traversal saveAs");

            let denied_read = c1.execute(CommandRequest::new(
                cmd("file.open"),
                json!({ "path": outside_doc_client.to_string_lossy() }),
            ));
            assert!(denied_read.is_err(), "sandbox must reject outside read");

            c1.execute(CommandRequest::new(
                cmd("file.saveAs"),
                json!({ "path": out_docx_1_client.to_string_lossy(), "format": "docx" }),
            ))
            .expect("c1 saveAs inside write root");
            c2.execute(CommandRequest::new(
                cmd("file.open"),
                json!({ "path": readable_doc_client.to_string_lossy() }),
            ))
            .expect("c2 open inside read root");
            let s1 = c1.snapshot().expect("c1 snapshot");
            let s2 = c2.snapshot().expect("c2 snapshot");
            assert!(s1.word_count >= 4);
            assert_eq!(s2.chrome_mode, ChromeMode::ClassicMenus);
            assert_eq!(s2.locale, Locale::Ar);
            assert_eq!(s2.direction, TextDirection::Rtl);
            done_ref.store(true, Ordering::Release);
        });

        let deadline = Instant::now() + Duration::from_secs(5);
        while !done.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline, "timed out pumping dual bridges");
            let d1 = bridge_1.drain_pending(&mut session_1);
            let d2 = bridge_2.drain_pending(&mut session_2);
            if d1 + d2 == 0 {
                thread::sleep(Duration::from_millis(1));
            }
        }
        bridge_1.drain_pending(&mut session_1);
        bridge_2.drain_pending(&mut session_2);
        client_handle.join().expect("client thread finished");
    });

    assert!(out_docx_1.exists());
    assert!(!forbidden_docx.exists());
    assert_eq!(session_2.chrome_mode(), ChromeMode::ClassicMenus);

    let key_1 = bridge_1.key_path().to_path_buf();
    let key_2 = bridge_2.key_path().to_path_buf();
    bridge_1.shutdown();
    bridge_2.shutdown();
    assert!(!key_1.exists(), "bridge 1 key file cleaned up");
    assert!(!key_2.exists(), "bridge 2 key file cleaned up");

    clear_active_recovery_on_discard(&session_2, Some(&worker_b.handle()));
    drop(session_2);
    worker_b.shutdown();
}

struct RevisionIdRef;
impl RevisionIdRef {
    const FIRST: rocx_contracts::RevisionId = rocx_contracts::RevisionId(1);
}

fn exercise_hostile_tile_and_geometry_inputs() {
    assert!(matches!(
        rgba_to_bgra_in_place(&mut [], 0, 10),
        Err(TileConversionError::InvalidDimensions { .. })
    ));
    assert!(matches!(
        rgba_to_bgra_in_place(&mut [0; 4], u32::MAX, u32::MAX),
        Err(TileConversionError::InvalidDimensions { .. })
    ));
    assert!(matches!(
        rgba_tile_into_render_image(RgbaTile {
            width_px: 2,
            height_px: 2,
            pixels: vec![0; 5],
        }),
        Err(TileConversionError::LengthMismatch { .. })
    ));

    for bad_scale in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -10.0, 0.0, 1e9] {
        let s = effective_raster_scale(bad_scale, f32::NAN);
        assert!(s.is_finite() && s > 0.0);
        let _ = scale_key_milli(bad_scale);
    }

    let mut blank_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let layout = blank_session.ensure_layout().unwrap().clone();
    let geom = DocumentViewportGeometry::from_layout(&layout, f64::NAN, f64::INFINITY, -5.0);
    assert!(geom.total_width_px.is_finite() && geom.total_height_px.is_finite());

    let planned = plan_visible_tiles(
        &geom.planner_pages(),
        &[123],
        (f64::NAN, f64::NEG_INFINITY, -1.0, f64::INFINITY),
        f64::NAN,
        f32::NAN,
    );
    assert!(planned.len() <= 64);

    // Out-of-bounds `usize::MAX` page indices reject cleanly in paint & tile caches.
    let paint_cache = PagePaintCache::default();
    assert!(paint_cache.page(usize::MAX).is_none());
    let mut tile_cache = TileCache::default();
    let bad_page_tile = rgba_tile_into_render_image(RgbaTile {
        width_px: 2,
        height_px: 2,
        pixels: vec![255; 16],
    })
    .expect("valid 2x2 synthetic tile");
    let bad_page_key = TileKey {
        page_index: usize::MAX,
        content_hash: 123,
        scale_key_milli: 1000,
        col: 0,
        row: 0,
        clip_y_band_px: (0, 0),
    };
    tile_cache.invalidate_stale_page_tiles(usize::MAX, 42);
    assert!(!tile_cache.accept_rasterized_tile(bad_page_key, 16, bad_page_tile, &[123], 1000));
    assert!(tile_cache.get_and_touch(&bad_page_key).is_none());
}

fn exercise_hostile_keymap_and_clipboard_inputs() {
    let huge = "X".repeat(64 * 1024);
    let keys = [
        Keystroke {
            modifiers: Modifiers::default(),
            key: String::new(),
            key_char: None,
        },
        Keystroke {
            modifiers: Modifiers {
                control: true,
                alt: true,
                ..Modifiers::default()
            },
            key: "@".to_owned(),
            key_char: Some("@".to_owned()),
        },
        Keystroke {
            modifiers: Modifiers::default(),
            key: "a".to_owned(),
            key_char: Some(huge),
        },
        Keystroke {
            modifiers: Modifiers {
                platform: true,
                shift: true,
                ..Modifiers::default()
            },
            key: "nonexistent-key-name".to_owned(),
            key_char: Some("🚀".to_owned()),
        },
    ];
    for platform in [KeyPlatform::Windows, KeyPlatform::MacOs] {
        for ime in [false, true] {
            for ks in &keys {
                let _: KeyDispatch = translate_keystroke(ks, platform, ime);
            }
        }
    }

    // Hostile PNG decode / bomb dimensions / failing OS clipboard never panic or allocate huge RGBA.
    assert!(matches!(
        png_to_rgba_image(b""),
        Err(NativeIoError::PayloadTooLarge(_))
    ));
    assert!(matches!(
        png_to_rgba_image(b"\x89PNG\r\n\x1a\ncorrupt-payload"),
        Err(NativeIoError::InvalidImage(_))
    ));
    let mut bomb_png = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, // PNG magic
        0x00, 0x00, 0x00, 0x0D, // IHDR length 13
        b'I', b'H', b'D', b'R', // IHDR
        0x00, 0x01, 0x86, 0xA0, // width = 100_000
        0x00, 0x01, 0x86, 0xA0, // height = 100_000
        0x08, 0x06, 0x00, 0x00, 0x00, // RGBA8
        0x00, 0x00, 0x00, 0x00,
    ];
    assert!(matches!(
        png_to_rgba_image(&bomb_png),
        Err(NativeIoError::InvalidImage(_))
    ));
    bomb_png.clear();

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut failing_clip = MemoryClipboard {
        payload: ClipboardPayload::default(),
        fail_reads: true,
        fail_writes: true,
    };
    let _ = sync_copy_or_cut(&mut session, false, &mut failing_clip);
    assert!(paste_from_backend(&mut session, PasteMode::KeepTextOnly, &mut failing_clip).is_err());

    // Malformed HTML + corrupt PNG payloads delivered through `fail_reads: false` clipboard never panic.
    let mut hostile_html_clip = MemoryClipboard {
        payload: ClipboardPayload {
            plain_text: Some("SafeFallback".to_owned()),
            word_html: Some(
                "<script>alert(1)</script><p><span style=\"width:9999999px\">Hi</span></p>"
                    .to_owned(),
            ),
            ooxml_fragment: None,
            png_bytes: None,
        },
        fail_reads: false,
        fail_writes: false,
    };
    assert!(
        paste_from_backend(
            &mut session,
            PasteMode::KeepSourceFormatting,
            &mut hostile_html_clip
        )
        .is_ok()
    );

    let mut corrupt_png_clip = MemoryClipboard {
        payload: ClipboardPayload {
            plain_text: None,
            word_html: None,
            ooxml_fragment: None,
            png_bytes: Some(b"\x89PNG\r\n\x1a\ncorrupted-image-stream".to_vec()),
        },
        fail_reads: false,
        fail_writes: false,
    };
    assert!(
        paste_from_backend(
            &mut session,
            PasteMode::KeepSourceFormatting,
            &mut corrupt_png_clip
        )
        .is_err()
    );

    let cli_err = parse_cli_args(
        ["rocx", "--control", "70000"]
            .into_iter()
            .map(str::to_owned),
    );
    assert!(cli_err.is_err());
    let traversal_err = parse_cli_args(
        ["rocx", "--control-instance", "../../escape"]
            .into_iter()
            .map(str::to_owned),
    );
    assert!(traversal_err.is_err());
}

fn exercise_hostile_print_dialog_inputs() {
    let cat = catalog(Locale::En);
    let mut empty_dlg = PrintDialogState::new(&[], cat);
    empty_dlg.copies_text = "0".to_owned();
    empty_dlg.rebuild_plan_and_imposed(cat);
    assert_eq!(empty_dlg.imposed_sheet_count(), 0);

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut dlg = PrintDialogState::from_session(&mut session, cat);
    for bad_copies in ["0", "-5", "99999999", "not-a-number", ""] {
        dlg.copies_text = bad_copies.to_owned();
        dlg.rebuild_plan_and_imposed(cat);
        assert!(dlg.validation_error.is_some());
    }
    dlg.copies_text = "1".to_owned();
    dlg.range_all = false;
    for bad_range in ["", "0", "9999-1", "1-1000000", "abc,def", "; DROP TABLE"] {
        dlg.page_range_text = bad_range.to_owned();
        dlg.rebuild_plan_and_imposed(cat);
        assert!(dlg.validation_error.is_some());
    }

    let safe_title = sanitize_job_title("../../etc/passwd\r\n\0; rm -rf /");
    assert!(!safe_title.contains('\r') && !safe_title.contains('\n') && !safe_title.contains('\0'));

    let err_pdf = build_print_pdf(
        &[],
        session.fonts(),
        &rocx_print::PrintPipelineConfig::default(),
    );
    assert!(matches!(
        err_pdf,
        Err(PrintError::InvalidRange(_)
            | PrintError::InvalidImposition(_)
            | PrintError::PdfBuild(_))
    ));
    let _allowed_empty_set: BTreeSet<String> = BTreeSet::new();
}

#[test]
fn zero_hostile_panics_in_desktop_tile_keymap_clipboard_and_print_adapters() {
    exercise_hostile_tile_and_geometry_inputs();
    exercise_hostile_keymap_and_clipboard_inputs();
    exercise_hostile_print_dialog_inputs();
}
