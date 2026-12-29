#![forbid(unsafe_code)]

//! Milestone 8 end-to-end desktop integration suite covering dual-chrome Review parity,
//! markup painting / `PagePaintCache` / AccessKit / Print alignment, threaded comments + margin
//! balloons + Reviewing pane + protection enforcement, sandboxed TCP Compare & Keep-Standard
//! Version History, and 14-locale + RTL divider/balloon coverage.

use std::collections::BTreeMap;
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rocx::a11y_bridge::build_a11y_document_snapshot;
use rocx::chrome_router::{
    ChromeActivationResult, HostChromeRouter, NoopChromeCallbacks, ProjectedClassicMenuItem,
};
use rocx::cli::{CliArgs, parse_cli_args};
use rocx::control_bridge::ControlBridge;
use rocx::native_io::execute_save_direct;
use rocx::profile::{
    DesktopSettings, ProfilePaths, ProfilePathsDesktopExt as _, load_startup_session,
    resolve_version_store,
};
use rocx::state::{ActiveDialog, ActivePanel, DocumentWindowState};
use rocx::tile_cache::PagePaintCache;
use rocx::ui::banners::{BannerKind, collect_document_banners};
use rocx::ui::canvas::{
    CanvasCommentBalloon, DocumentViewportGeometry, build_context_menu_snapshot,
    layout_margin_comment_balloons,
};
use rocx::ui::classic::{
    ClassicMenuBarState, ClassicToolbarKind, MenuBarNavOutcome, all_classic_menu_label_keys,
    toggle_classic_toolbar_visibility, visible_classic_menus, visible_classic_toolbars,
};
use rocx::ui::dialogs::compare_dialog::{CompareDialogState, SaveNamedVersionDialogState};
use rocx::ui::dialogs::{dialog_title_for_kind, print_dialog};
use rocx::ui::review_panes::{
    CommentsPaneModel, ReviewingPaneModel, all_review_pane_i18n_keys, create_comment_command,
    delete_comment_command, edit_comment_command, jump_to_change_group, jump_to_comment,
    reply_comment_command, resolve_comment_command,
};
use rocx::ui::ribbon::{SidePaneLogicalDividerEdge, visible_ribbon_tabs};
use rocx::ui::slot_widgets::{
    clear_reviewer_filter_payload, markup_mode_presets, slot_icon, slot_tooltip_text,
    toggle_markup_category_payload, toggle_reviewer_filter_payload,
};
use rocx::ui::status_bar::{StatusBarModel, resolve_caret_formatting};
use rocx::ui::version_pane::{VersionHistoryPaneModel, all_version_and_compare_i18n_keys};
use rocx_commands::{
    CLASSIC_MENUS, CLASSIC_TOOLBARS, ChromeMode, CommandError, CommandOutcome, CommandRequest,
    ControlClient, DocumentSelection, EditorSession, PathSandbox, RIBBON_TABS, SessionConfig,
    SlotState,
};
use rocx_contracts::{
    AuthorIdentity, CommandId, ControlErrorCode, MarkupFilter, MarkupViewMode, NodeId,
    ResourceLimits, RevisionId,
};
use rocx_i18n::{Locale, TextDirection, catalog};
use rocx_layout::{CaretPosition, PageCommentAnchor};
use rocx_paint_ir::Rgba8;
use rocx_paint_ir::painter::PaintOptions;
use rocx_review::{CommentService, RevisionInventory};
use rocx_store::{
    NodeKind, OoxmlAttribute, OoxmlElement, OoxmlPackage, PrefixTag, StoryScope,
    TemplateUpdateOutcome, XmlNamespace, ensure_settings_part, ops::find_element_in_part,
    project_final_paragraph_text, read_tracking_settings, read_zip_bounded, semantic_digest,
    upsert_settings_element, validate_package_invariants,
};
use rocx_versioning::VersionKind;
use serde_json::{Value, json};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("rocx-m8-it-{prefix}-{}-{seq}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create M8 integration temp dir");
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

fn cmd(id: &str) -> CommandId {
    CommandId::new(id).expect("valid CommandId")
}

fn exec(session: &mut EditorSession, id: &str, params: Value) -> CommandOutcome {
    session
        .execute_command(CommandRequest::new(cmd(id), params))
        .unwrap_or_else(|err| panic!("command `{id}` failed: {err}"))
}

fn create_window_state(prefix: &str) -> (TempDirGuard, DocumentWindowState) {
    let root = TempDirGuard::new(prefix);
    let profile = ProfilePaths::from_root(root.path().join("profile"));
    let settings = profile.ensure_initialized().expect("init profile");
    let startup = load_startup_session(&CliArgs::default(), &profile, &settings)
        .expect("load startup session");
    let state = DocumentWindowState::from_startup(
        startup.session,
        profile,
        settings,
        startup.template_update,
        startup.sandbox_active,
    );
    (root, state)
}

fn with_document_protection(session: &EditorSession, edit_mode: &str) -> EditorSession {
    let mut pkg = session.package().clone();
    ensure_settings_part(&mut pkg).expect("ensure settings part");
    let prot = OoxmlElement {
        id: NodeId(0),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("documentProtection"),
        meta: None,
        attributes: Box::new([
            OoxmlAttribute::new(
                XmlNamespace::Wml,
                Arc::from("edit"),
                Some(Arc::from("w")),
                edit_mode,
            ),
            OoxmlAttribute::new(
                XmlNamespace::Wml,
                Arc::from("enforcement"),
                Some(Arc::from("w")),
                "1",
            ),
        ]),
        children: Box::new([]),
    };
    upsert_settings_element(&mut pkg, "documentProtection", Some(prot))
        .expect("upsert documentProtection");
    let bytes = pkg.to_bytes().expect("serialize protected package");
    let (reloaded, _) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload protected");
    EditorSession::from_package(
        reloaded,
        session.lifecycle().source_path.clone(),
        SessionConfig {
            locale: session.locale(),
            chrome_mode: session.chrome_mode(),
            sandbox: session.sandbox().clone(),
            author: session.author().clone(),
            markup_mode: session.markup_mode(),
            markup_filter: session.markup_filter().clone(),
            version_store: session.version_store().cloned(),
            ..SessionConfig::default()
        },
    )
    .expect("create protected session")
}

fn final_body_text(session: &EditorSession) -> String {
    let mut out = String::new();
    for (idx, &pid) in session
        .store()
        .body()
        .index()
        .paragraphs()
        .iter()
        .enumerate()
    {
        if idx > 0 {
            out.push('\n');
        }
        if let Some(el) = find_element_in_part(session.package().main_part(), pid) {
            out.push_str(&project_final_paragraph_text(el));
        }
    }
    out
}

fn collect_menu_slots(
    items: &[ProjectedClassicMenuItem],
    out: &mut BTreeMap<&'static str, SlotState>,
) {
    for item in items {
        match item {
            ProjectedClassicMenuItem::Slot(slot) => {
                out.insert(slot.descriptor.id, slot.state.clone());
            }
            ProjectedClassicMenuItem::Separator => {}
            ProjectedClassicMenuItem::Submenu { items, .. } => {
                collect_menu_slots(items, out);
            }
        }
    }
}

fn assert_review_chrome_parity(state: &DocumentWindowState) {
    let tabs = visible_ribbon_tabs(&state.session, &state.chrome);
    let menus = visible_classic_menus(&state.session, &state.chrome);
    let toolbars = HostChromeRouter::project_classic_toolbars(&state.session, &state.chrome);

    let ref_idx = tabs
        .iter()
        .position(|t| t.id == "references")
        .expect("references tab");
    let review_idx = tabs
        .iter()
        .position(|t| t.id == "review")
        .expect("review tab");
    let tools_idx = tabs
        .iter()
        .position(|t| t.id == "tools")
        .expect("tools tab");
    let view_idx = tabs.iter().position(|t| t.id == "view").expect("view tab");
    assert!(ref_idx < review_idx && review_idx < tools_idx && tools_idx < view_idx);
    let group_ids: Vec<&str> = tabs[review_idx].groups.iter().map(|g| g.id).collect();
    assert_eq!(
        group_ids,
        vec![
            "review.comments",
            "review.tracking",
            "review.redaction",
            "review.changes",
            "review.compare",
            "review.history",
        ]
    );
    let tools_group_ids: Vec<&str> = tabs[tools_idx].groups.iter().map(|g| g.id).collect();
    assert_eq!(
        tools_group_ids,
        vec![
            "tools.proofing",
            "tools.utilities",
            "tools.master",
            "tools.settings",
        ]
    );

    assert_eq!(menus.len(), 10);
    assert_eq!(ClassicMenuBarState::default().menu_count, 10);
    assert_eq!(menus[7].id, "review");

    let mut ribbon_slots = BTreeMap::new();
    for tab in &tabs {
        for group in &tab.groups {
            for slot in &group.slots {
                ribbon_slots.insert(slot.descriptor.id, slot.state.clone());
            }
        }
    }

    let mut classic_slots = BTreeMap::new();
    for menu in &menus {
        collect_menu_slots(&menu.items, &mut classic_slots);
    }
    for tb in &toolbars {
        for slot in &tb.slots {
            classic_slots.insert(slot.descriptor.id, slot.state.clone());
        }
    }

    let review_slots = [
        "review.track_changes",
        "review.markup_mode",
        "review.show_markup",
        "review.reviewing_pane",
        "review.accept",
        "review.accept_next",
        "review.accept_all",
        "review.reject",
        "review.reject_next",
        "review.reject_all",
        "review.prev_change",
        "review.next_change",
        "comment.new",
        "comment.delete",
        "comment.prev",
        "comment.next",
        "comment.show_pane",
        "compare.documents",
        "version.history",
        "version.save_named",
        "review.protectDocument",
    ];
    for id in review_slots {
        let rib = ribbon_slots.get(id).expect("review slot in ribbon");
        let cls = classic_slots.get(id).expect("review slot in classic");
        assert_eq!(rib, cls, "dual chrome mismatch for `{id}`");
    }
}

fn setup_dual_chrome_tracked_session(state: &mut DocumentWindowState) {
    let mut cb = NoopChromeCallbacks;
    assert_eq!(state.chrome.chrome_mode, ChromeMode::ModernRibbon);
    state.chrome.active_ribbon_tab = "review";
    assert_review_chrome_parity(state);

    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": "Alpha baseline paragraph." }),
    );

    let to_classic = HostChromeRouter::activate_slot(
        state,
        "view.chrome_mode",
        Some(json!({ "mode": "classic" })),
        &mut cb,
    );
    assert!(matches!(
        to_classic,
        ChromeActivationResult::Executed { .. }
    ));
    assert_eq!(state.chrome.chrome_mode, ChromeMode::ClassicMenus);
    assert_eq!(state.session.chrome_mode(), ChromeMode::ClassicMenus);
    assert!(
        !visible_classic_toolbars(&state.session, &state.chrome)
            .iter()
            .any(|tb| tb.id == "reviewing")
    );

    assert!(toggle_classic_toolbar_visibility(
        state,
        ClassicToolbarKind::Reviewing
    ));
    assert!(
        visible_classic_toolbars(&state.session, &state.chrome)
            .iter()
            .any(|tb| tb.id == "reviewing")
    );
    let persisted = DesktopSettings::load(&state.profile.settings_path()).expect("load settings");
    assert!(persisted.show_classic_reviewing_toolbar);
    assert_review_chrome_parity(state);

    // Toggle Track Changes on in Classic mode and confirm status bar + banner alignment.
    let tc_on = HostChromeRouter::activate_slot(state, "review.track_changes", None, &mut cb);
    assert!(matches!(tc_on, ChromeActivationResult::Executed { .. }));
    assert!(
        HostChromeRouter::slot_state(&state.session, &state.chrome, "review.track_changes").active
    );
    let caret_fmt = resolve_caret_formatting(&state.session);
    let status = StatusBarModel::from_state(
        state,
        &rocx_commands::compute_word_count(&state.session),
        &caret_fmt,
        1,
        1,
    );
    assert!(status.track_revisions);
    let banners = collect_document_banners(state, &[]);
    assert!(banners.iter().any(|b| b.kind == BannerKind::TrackedChanges));

    // Switch back to Modern Ribbon and verify Track Changes + Review tab stay active.
    let to_modern = HostChromeRouter::activate_slot(
        state,
        "view.chrome_mode",
        Some(json!({ "mode": "modern" })),
        &mut cb,
    );
    assert!(matches!(to_modern, ChromeActivationResult::Executed { .. }));
    assert_eq!(state.chrome.chrome_mode, ChromeMode::ModernRibbon);
    assert!(
        HostChromeRouter::slot_state(&state.session, &state.chrome, "review.track_changes").active
    );
    assert_review_chrome_parity(state);

    // Author tracked edits from Alice and Bob + an anchored comment.
    state
        .session
        .set_author(AuthorIdentity::new("Alice", Some("AL")).expect("alice"));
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
                    utf16_offset: 6,
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 14,
                },
            )
            .expect("select baseline"),
        )
        .expect("set selection");
    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": "revised" }),
    );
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
            .expect("select comment span"),
        )
        .expect("set comment selection");
    exec(
        &mut state.session,
        "comment.create",
        json!({ "text": "Alice comment" }),
    );

    let end_u16 = u32::try_from(final_body_text(&state.session).encode_utf16().count()).unwrap();
    state
        .session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: end_u16,
            },
        ))
        .expect("move to end");
    state
        .session
        .set_author(AuthorIdentity::new("Bob", Some("BO")).expect("bob"));
    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": " bobNote" }),
    );
}

fn paint_with_session(cache: &mut PagePaintCache, session: &mut EditorSession) -> u64 {
    let layout = session.ensure_layout().expect("ensure layout").clone();
    let rev = session.snapshot().revision;
    let opts = PaintOptions {
        include_proofing_squiggles: false,
        include_selection_highlights: Vec::new(),
        paper_color: Rgba8::WHITE,
        markup_mode: session.markup_mode(),
        show_comment_highlights: session.markup_filter().show_comments,
        active_comment_id: session.active_comment_id().map(str::to_owned),
        show_formatting_marks: false,
        dark_canvas: false,
        ..PaintOptions::default()
    };
    cache
        .ensure_painted(rev, &layout, session.package(), session.fonts(), &opts)
        .expect("paint cache succeeds");
    cache.page(0).expect("page 0 painted").1
}

fn verify_paint_cache_modes_and_filter(state: &mut DocumentWindowState) {
    let mut cb = NoopChromeCallbacks;
    let mut cache = PagePaintCache::default();
    let mut mode_hashes = BTreeMap::new();
    for (wire, expected) in [
        ("allMarkup", MarkupViewMode::AllMarkup),
        ("simpleMarkup", MarkupViewMode::SimpleMarkup),
        ("noMarkup", MarkupViewMode::NoMarkup),
        ("original", MarkupViewMode::Original),
    ] {
        let res = HostChromeRouter::activate_slot(
            state,
            "review.markup_mode",
            Some(json!(wire)),
            &mut cb,
        );
        assert!(matches!(res, ChromeActivationResult::Executed { .. }));
        assert_eq!(state.session.markup_mode(), expected);
        mode_hashes.insert(wire, paint_with_session(&mut cache, &mut state.session));
    }

    assert_ne!(mode_hashes["allMarkup"], mode_hashes["simpleMarkup"]);
    assert_ne!(mode_hashes["simpleMarkup"], mode_hashes["noMarkup"]);
    assert_ne!(mode_hashes["allMarkup"], mode_hashes["noMarkup"]);
    assert_ne!(mode_hashes["original"], mode_hashes["noMarkup"]);
    assert_ne!(mode_hashes["original"], mode_hashes["allMarkup"]);

    // Filter changes in AllMarkup must invalidate PagePaintCache at identical revision.
    HostChromeRouter::activate_slot(
        state,
        "review.markup_mode",
        Some(json!("allMarkup")),
        &mut cb,
    );
    let rev_before = state.session.snapshot().revision;
    let base_hash = paint_with_session(&mut cache, &mut state.session);

    let hide_bob = toggle_reviewer_filter_payload(state.session.markup_filter(), "Bob");
    HostChromeRouter::activate_slot(state, "review.show_markup", Some(hide_bob), &mut cb);
    assert_eq!(state.session.snapshot().revision, rev_before);
    let bob_hidden_hash = paint_with_session(&mut cache, &mut state.session);
    assert_ne!(bob_hidden_hash, base_hash);

    let hide_comments =
        toggle_markup_category_payload(state.session.markup_filter(), "showComments");
    HostChromeRouter::activate_slot(state, "review.show_markup", Some(hide_comments), &mut cb);
    assert_eq!(state.session.snapshot().revision, rev_before);
    let no_comments_hash = paint_with_session(&mut cache, &mut state.session);
    assert_ne!(no_comments_hash, bob_hidden_hash);

    HostChromeRouter::activate_slot(
        state,
        "review.show_markup",
        Some(clear_reviewer_filter_payload()),
        &mut cb,
    );
    let restore_comments =
        toggle_markup_category_payload(state.session.markup_filter(), "showComments");
    HostChromeRouter::activate_slot(state, "review.show_markup", Some(restore_comments), &mut cb);
    assert_active_comment_cache_invalidation(state, &mut cache, rev_before);
}

fn assert_active_comment_cache_invalidation(
    state: &mut DocumentWindowState,
    cache: &mut PagePaintCache,
    rev_before: RevisionId,
) {
    let alice_cid = CommentsPaneModel::from_session(&state.session, None).threads[0]
        .comment_id
        .clone();
    state.session.set_active_comment_id(None);
    assert_eq!(state.session.snapshot().revision, rev_before);
    let inactive_hash = paint_with_session(cache, &mut state.session);

    assert!(jump_to_comment(&mut state.session, &alice_cid).is_some());
    assert_eq!(state.session.active_comment_id(), Some(alice_cid.as_str()));
    assert_eq!(state.session.snapshot().revision, rev_before);
    let active_hash = paint_with_session(cache, &mut state.session);
    assert_ne!(active_hash, inactive_hash);

    state.session.set_active_comment_id(None);
    assert_eq!(state.session.snapshot().revision, rev_before);
    let cleared_hash = paint_with_session(cache, &mut state.session);
    assert_eq!(cleared_hash, inactive_hash);
}

fn verify_a11y_and_print_alignment(state: &mut DocumentWindowState) {
    let mut cb = NoopChromeCallbacks;
    let p0 = state.session.store().body().index().paragraphs()[0];
    let part_id = state.session.package().main_part_id().clone();
    let mut print_hashes = BTreeMap::new();

    for (wire, mode) in [
        ("allMarkup", MarkupViewMode::AllMarkup),
        ("simpleMarkup", MarkupViewMode::SimpleMarkup),
        ("noMarkup", MarkupViewMode::NoMarkup),
        ("original", MarkupViewMode::Original),
    ] {
        HostChromeRouter::activate_slot(state, "review.markup_mode", Some(json!(wire)), &mut cb);
        assert_eq!(state.session.markup_mode(), mode);
        let p0_elem = find_element_in_part(state.session.package().main_part(), p0).expect("p0");
        let projected = state.session.project_paragraph_text(p0_elem);
        let sel_end = u32::try_from(projected.encode_utf16().count().min(5)).unwrap();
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
                        utf16_offset: sel_end,
                    },
                )
                .expect("valid a11y selection"),
            )
            .expect("select range");

        let layout = state.session.ensure_layout().expect("layout").clone();
        let geom = DocumentViewportGeometry::from_layout(&layout, 1280.0, 1.0, 1.0);
        let a11y =
            build_a11y_document_snapshot(&state.session, &layout, &[0], Some(&geom), (0.0, 0.0));
        assert_eq!(a11y.runs.len(), 1);
        assert_eq!(a11y.runs[0].utf8_text, projected);
        let sum_bytes: usize = a11y.runs[0]
            .character_lengths
            .iter()
            .map(|&n| usize::from(n))
            .sum();
        assert_eq!(sum_bytes, a11y.runs[0].utf8_text.len());
        let sel = a11y.selection.expect("selection mapped into TextRun");
        assert_eq!((sel.anchor_run_index, sel.anchor_char_index), (0, 0));
        assert_eq!(sel.focus_char_index, 5);

        match mode {
            MarkupViewMode::AllMarkup => {
                assert!(projected.contains("baseline") && projected.contains("revised"));
                assert!(projected.contains("bobNote"));
            }
            MarkupViewMode::SimpleMarkup | MarkupViewMode::NoMarkup => {
                assert_eq!(projected, "Alpha revised paragraph. bobNote");
            }
            MarkupViewMode::Original => {
                assert_eq!(projected, "Alpha baseline paragraph.");
            }
        }

        let clean_pages = print_dialog::paint_clean_source_pages(&mut state.session);
        assert_eq!(clean_pages.len(), 1);
        print_hashes.insert(wire, clean_pages[0].content_hash());
    }

    assert_ne!(print_hashes["allMarkup"], print_hashes["noMarkup"]);
    assert_ne!(print_hashes["simpleMarkup"], print_hashes["noMarkup"]);
    assert_ne!(print_hashes["original"], print_hashes["noMarkup"]);
    assert_ne!(print_hashes["allMarkup"], print_hashes["original"]);
}

#[test]
fn dual_chrome_review_parity_markup_painting_and_a11y_alignment() {
    let (_guard, mut state) = create_window_state("dual-chrome-review");
    setup_dual_chrome_tracked_session(&mut state);
    verify_paint_cache_modes_and_filter(&mut state);
    verify_a11y_and_print_alignment(&mut state);
}

fn seed_multi_page_comment_threads(state: &mut DocumentWindowState) -> Vec<String> {
    let mut cb = NoopChromeCallbacks;
    HostChromeRouter::activate_slot(
        state,
        "review.markup_mode",
        Some(json!("allMarkup")),
        &mut cb,
    );
    let open_comments = HostChromeRouter::activate_slot(state, "comment.show_pane", None, &mut cb);
    assert!(matches!(
        open_comments,
        ChromeActivationResult::HostViewToggled {
            slot_id: "comment.show_pane",
            active: true
        }
    ));
    assert_eq!(state.chrome.active_panel, ActivePanel::Comments);
    assert!(state.session.comments_pane_open());

    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": "Alpha beta gamma delta" }),
    );
    let p0 = state.session.store().body().index().paragraphs()[0];
    let part_id = state.session.package().main_part_id().clone();
    for (start, end, body) in [
        (0_u32, 5_u32, "First note"),
        (6, 10, "Second note"),
        (11, 16, "Third note"),
    ] {
        state
            .session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: start,
                    },
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: end,
                    },
                )
                .expect("comment range"),
            )
            .expect("select span");
        exec(
            &mut state.session,
            "comment.create",
            json!({ "text": body }),
        );
    }

    let end_u16 = u32::try_from("Alpha beta gamma delta".encode_utf16().count()).unwrap();
    state
        .session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: end_u16,
            },
        ))
        .expect("end caret");
    exec(&mut state.session, "edit.insertPageBreak", json!({}));
    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": "Page two text" }),
    );
    state
        .session
        .execute_command(create_comment_command("Page two note").expect("cmd"))
        .expect("create page 2 comment");

    let layout = state.session.ensure_layout().expect("layout").clone();
    assert_eq!(layout.pages.len(), 2);
    let model = CommentsPaneModel::from_session(&state.session, Some(&layout));
    assert_eq!(model.threads.len(), 4);
    assert_eq!(model.threads[0].anchor_page, Some(0));
    assert_eq!(model.threads[3].anchor_page, Some(1));
    model.threads.into_iter().map(|t| t.comment_id).collect()
}

fn verify_comment_crud_and_jump(state: &mut DocumentWindowState, ids: &[String]) {
    state
        .session
        .execute_command(reply_comment_command(&ids[0], "Threaded reply").expect("reply cmd"))
        .expect("reply comment");
    state
        .session
        .execute_command(edit_comment_command(&ids[0], "Edited first note").expect("edit cmd"))
        .expect("edit comment");
    state
        .session
        .execute_command(resolve_comment_command(&ids[0], true).expect("resolve cmd"))
        .expect("resolve comment");

    let resolved = CommentsPaneModel::from_session(&state.session, None);
    assert_eq!(resolved.threads[0].text, "Edited first note");
    assert_eq!(resolved.threads[0].replies.len(), 1);
    assert_eq!(resolved.threads[0].replies[0].text, "Threaded reply");
    assert!(resolved.threads[0].done);

    state
        .session
        .execute_command(resolve_comment_command(&ids[0], false).expect("reopen cmd"))
        .expect("reopen comment");
    assert!(!CommentsPaneModel::from_session(&state.session, None).threads[0].done);

    let _ = state.session.ensure_layout().expect("layout");
    let jumped = jump_to_comment(&mut state.session, &ids[1]);
    assert_eq!(jumped.map(|(page, _)| page), Some(0));
    let after_jump = CommentsPaneModel::from_session(
        &state.session,
        state.session.cached_layout().map(Arc::as_ref),
    );
    assert_eq!(
        after_jump.active_comment_id.as_deref(),
        Some(ids[1].as_str())
    );
    assert!(after_jump.threads[1].active && !after_jump.threads[0].active);
}

fn assert_balloon_stacking_for_dir(
    balloons: &[CanvasCommentBalloon],
    geom: &DocumentViewportGeometry,
    is_rtl: bool,
) {
    assert_eq!(balloons.len(), 4);
    let page0_balloons: Vec<&CanvasCommentBalloon> =
        balloons.iter().filter(|b| b.page_index == 0).collect();
    assert_eq!(page0_balloons.len(), 3);
    for pair in page0_balloons.windows(2) {
        assert!(
            pair[0].card_y_px + pair[0].card_height_px + 4.0 <= pair[1].card_y_px,
            "balloons overlapped: {:?} vs {:?}",
            pair[0],
            pair[1]
        );
    }
    for balloon in balloons {
        let page = geom
            .page_screen_rect(balloon.page_index)
            .expect("page rect");
        if is_rtl {
            assert!(balloon.card_x_px >= 0.0);
            assert!(balloon.card_x_px + balloon.card_width_px < page.screen_x_px);
        } else {
            assert!(balloon.card_x_px > page.screen_x_px + page.screen_width_px);
            assert!(balloon.card_x_px + balloon.card_width_px <= geom.total_width_px);
        }
    }
}

fn verify_comment_balloons_ltr_rtl_and_hidden(state: &mut DocumentWindowState, ids: &[String]) {
    let layout = state.session.ensure_layout().expect("layout").clone();
    let geom = DocumentViewportGeometry::from_layout(&layout, 1280.0, 1.0, 1.0);
    let threads = CommentService::list_threads(state.session.package(), Some(&layout))
        .expect("list comment threads");
    let anchors: Vec<(usize, PageCommentAnchor)> = layout
        .pages
        .iter()
        .flat_map(|p| {
            p.comment_anchors
                .iter()
                .cloned()
                .map(move |a| (p.page_index, a))
        })
        .collect();

    let ltr = layout_margin_comment_balloons(
        &threads,
        &anchors,
        &geom,
        MarkupViewMode::AllMarkup,
        state.session.markup_filter(),
        state.session.active_comment_id(),
        state.session.direction().is_rtl(),
    );
    assert_balloon_stacking_for_dir(&ltr, &geom, false);
    assert!(ltr.iter().any(|b| b.comment_id == ids[1] && b.active));

    for tag in ["ar", "he"] {
        exec(
            &mut state.session,
            "view.set_locale",
            json!({ "locale": tag }),
        );
        assert!(state.session.direction().is_rtl());
        let rtl = layout_margin_comment_balloons(
            &threads,
            &anchors,
            &geom,
            MarkupViewMode::AllMarkup,
            state.session.markup_filter(),
            state.session.active_comment_id(),
            state.session.direction().is_rtl(),
        );
        assert_balloon_stacking_for_dir(&rtl, &geom, true);
    }
    exec(
        &mut state.session,
        "view.set_locale",
        json!({ "locale": "en" }),
    );

    for hidden_mode in [MarkupViewMode::NoMarkup, MarkupViewMode::Original] {
        assert!(
            layout_margin_comment_balloons(
                &threads,
                &anchors,
                &geom,
                hidden_mode,
                &MarkupFilter::default(),
                None,
                false,
            )
            .is_empty()
        );
    }
    let no_comments = MarkupFilter {
        show_comments: false,
        ..MarkupFilter::default()
    };
    assert!(
        layout_margin_comment_balloons(
            &threads,
            &anchors,
            &geom,
            MarkupViewMode::AllMarkup,
            &no_comments,
            None,
            false,
        )
        .is_empty()
    );

    state
        .session
        .execute_command(delete_comment_command(&ids[3]).expect("delete cmd"))
        .expect("delete fourth comment");
    let remaining = CommentsPaneModel::from_session(&state.session, None);
    assert_eq!(remaining.threads.len(), 3);
}

fn seed_two_author_changes_and_verify_reviewing_pane(state: &mut DocumentWindowState) {
    let mut cb = NoopChromeCallbacks;
    let p_last = *state
        .session
        .store()
        .body()
        .index()
        .paragraphs()
        .last()
        .expect("last para");
    let part_id = state.session.package().main_part_id().clone();
    state
        .session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p_last,
                utf16_offset: 0,
            },
        ))
        .expect("caret on p_last");

    HostChromeRouter::activate_slot(state, "review.track_changes", None, &mut cb);
    state
        .session
        .set_author(AuthorIdentity::new("Alice", Some("AL")).expect("alice"));
    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": "AliceChange " }),
    );
    state
        .session
        .set_author(AuthorIdentity::new("Bob", Some("BO")).expect("bob"));
    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": "BobChange " }),
    );

    let open_rev = HostChromeRouter::activate_slot(state, "review.reviewing_pane", None, &mut cb);
    assert!(matches!(
        open_rev,
        ChromeActivationResult::HostViewToggled {
            slot_id: "review.reviewing_pane",
            active: true
        }
    ));
    assert_eq!(state.chrome.active_panel, ActivePanel::Reviewing);
    assert!(state.session.reviewing_pane_open());
    assert!(!state.session.comments_pane_open());

    let model = ReviewingPaneModel::from_session(&state.session);
    assert!(model.total_count >= 2);
    assert_eq!(model.visible_count, model.total_count);
    assert!(model.can_accept_all && model.can_reject_all);
    assert!(model.reviewers.contains(&"Alice".to_owned()));
    assert!(model.reviewers.contains(&"Bob".to_owned()));

    HostChromeRouter::activate_slot(state, "review.next_change", None, &mut cb);
    let after_next = ReviewingPaneModel::from_session(&state.session);
    let first_gid = after_next
        .items
        .iter()
        .find(|i| i.active)
        .expect("active change after next")
        .group_id;
    let ctx = build_context_menu_snapshot(&mut state.session);
    assert!(ctx.can_add_comment);
    assert_eq!(ctx.active_revision_group_id, Some(first_gid.0));
    assert!(ctx.can_accept_change && ctx.can_reject_change);

    let second_gid = after_next.items[1].group_id;
    assert!(jump_to_change_group(&mut state.session, second_gid).is_some());
    assert_eq!(state.session.active_change_id(), Some(second_gid));

    HostChromeRouter::activate_slot(
        state,
        "review.accept",
        Some(json!({ "groupId": first_gid.0 })),
        &mut cb,
    );
    let remaining_after_accept = ReviewingPaneModel::from_session(&state.session);
    assert_eq!(remaining_after_accept.total_count, model.total_count - 1);

    let reject_gid = remaining_after_accept.items[0].group_id;
    HostChromeRouter::activate_slot(
        state,
        "review.reject",
        Some(json!({ "groupId": reject_gid.0 })),
        &mut cb,
    );
    assert_eq!(
        ReviewingPaneModel::from_session(&state.session).total_count,
        model.total_count - 2
    );

    // Ensure at least one tracked edit remains for protection-mode checks.
    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": "RemainingChange " }),
    );
}

fn verify_protection_mode_matrix(base_session: &EditorSession, profile: &ProfilePaths) {
    let mut cb = NoopChromeCallbacks;

    // 1. ReadOnly: navigation allowed; comment create/mutate and change accept/reject disabled.
    let mut ro_state = DocumentWindowState::from_startup(
        with_document_protection(base_session, "readOnly"),
        profile.clone(),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let ro_comments = CommentsPaneModel::from_session(&ro_state.session, None);
    assert!(!ro_comments.can_create && !ro_comments.can_mutate_comments);
    assert!(ro_comments.can_navigate);
    assert_eq!(
        ro_comments.disabled_reason.as_deref(),
        Some(
            catalog(Locale::En)
                .translate("disabledReason.viewing")
                .as_str()
        )
    );
    let ro_rev = ReviewingPaneModel::from_session(&ro_state.session);
    assert!(!ro_rev.can_accept_all && !ro_rev.can_reject_all);
    assert!(matches!(
        HostChromeRouter::activate_slot(&mut ro_state, "comment.new", None, &mut cb),
        ChromeActivationResult::Disabled {
            reason_key: "disabledReason.viewing",
            ..
        }
    ));
    let ro_ctx = build_context_menu_snapshot(&mut ro_state.session);
    assert!(!ro_ctx.can_add_comment && !ro_ctx.can_accept_change && !ro_ctx.can_reject_change);

    // 2. Comments protection: comments create/mutate allowed; accept/reject disabled.
    let mut cm_state = DocumentWindowState::from_startup(
        with_document_protection(base_session, "comments"),
        profile.clone(),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let cm_comments = CommentsPaneModel::from_session(&cm_state.session, None);
    assert!(cm_comments.can_create && cm_comments.can_mutate_comments && cm_comments.can_navigate);
    assert!(cm_comments.disabled_reason.is_none());
    let cm_rev = ReviewingPaneModel::from_session(&cm_state.session);
    assert!(!cm_rev.can_accept_all && !cm_rev.can_reject_all);
    assert!(matches!(
        HostChromeRouter::activate_slot(&mut cm_state, "review.accept_all", None, &mut cb),
        ChromeActivationResult::Disabled { .. }
    ));
    let cm_ctx = build_context_menu_snapshot(&mut cm_state.session);
    assert!(cm_ctx.can_add_comment && !cm_ctx.can_accept_change && !cm_ctx.can_reject_change);

    // 3. TrackedChanges protection: tracked authoring & comments allowed; tracking toggle & resolve disabled.
    let mut tc_state = DocumentWindowState::from_startup(
        with_document_protection(base_session, "trackedChanges"),
        profile.clone(),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let tc_rev = ReviewingPaneModel::from_session(&tc_state.session);
    assert!(!tc_rev.can_accept_all && !tc_rev.can_reject_all);
    assert_eq!(
        tc_rev.disabled_reason.as_deref(),
        Some(
            catalog(Locale::En)
                .translate("disabledReason.trackedOnly")
                .as_str()
        )
    );
    assert_eq!(
        HostChromeRouter::slot_state(&tc_state.session, &tc_state.chrome, "review.track_changes")
            .reason_key,
        Some("disabledReason.trackedOnly")
    );
    exec(
        &mut tc_state.session,
        "edit.insertText",
        json!({ "text": "ForcedTracked" }),
    );
    let tc_comments = CommentsPaneModel::from_session(&tc_state.session, None);
    assert!(tc_comments.can_create && tc_comments.can_mutate_comments);
}

#[test]
fn comments_balloons_reviewing_pane_and_protection_end_to_end() {
    let (_guard, mut state) = create_window_state("comments-reviewing-prot");
    let comment_ids = seed_multi_page_comment_threads(&mut state);
    verify_comment_crud_and_jump(&mut state, &comment_ids);
    verify_comment_balloons_ltr_rtl_and_hidden(&mut state, &comment_ids);
    seed_two_author_changes_and_verify_reviewing_pane(&mut state);
    verify_protection_mode_matrix(&state.session, &state.profile);
}

fn assert_keep_standard_docx(path: &Path) -> OoxmlPackage {
    let bytes = fs::read(path).expect("read saved .docx bytes");
    let zip = read_zip_bounded(&bytes, &ResourceLimits::DEFAULT).expect("read bounded zip");
    assert!(
        !zip.entries.iter().any(|entry| {
            let low = entry.key.to_ascii_lowercase();
            low.contains("version") || low.contains("customxml")
        }),
        "Keep-Standard violation: unexpected version/customXml zip entry in {}: {:?}",
        path.display(),
        zip.entries.iter().map(|e| &e.key).collect::<Vec<_>>()
    );

    let (saved_pkg, _) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("parse saved .docx");
    validate_package_invariants(&saved_pkg).expect("validate_package_invariants");

    for owner in [None, Some(saved_pkg.main_part_id())] {
        for rel in saved_pkg.relationships().for_owner(owner) {
            let rel_type = rel.rel_type.to_ascii_lowercase();
            let target = rel.raw_target.to_ascii_lowercase();
            assert!(
                !rel_type.contains("version")
                    && !rel_type.contains("customxml")
                    && !target.contains("version")
                    && !target.contains("customxml"),
                "Keep-Standard violation: unexpected relationship `{}` -> `{}`",
                rel.rel_type,
                rel.raw_target
            );
        }
    }
    saved_pkg
}

fn build_docx_bytes(text: &str) -> Vec<u8> {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank session");
    exec(&mut session, "edit.insertText", json!({ "text": text }));
    session.package().to_bytes().expect("serialize docx")
}

fn verify_sandbox_blocks_unlisted_versions_dir(
    profile: &ProfilePaths,
    settings: &DesktopSettings,
    read_root: &Path,
    write_root: &Path,
) {
    let cli = parse_cli_args([
        "rocx".to_owned(),
        "--profile-dir".to_owned(),
        profile.root().to_string_lossy().into_owned(),
        "--automation-read-root".to_owned(),
        read_root.to_string_lossy().into_owned(),
        "--automation-write-root".to_owned(),
        write_root.to_string_lossy().into_owned(),
    ])
    .expect("parse confined CLI without versions dir");
    let startup = load_startup_session(&cli, profile, settings).expect("startup");
    assert!(startup.sandbox_active);
    assert!(startup.session.version_store().is_none());
    let model = VersionHistoryPaneModel::from_session(&startup.session);
    assert!(!model.has_version_store);
    assert_eq!(
        model.disabled_reason_key,
        Some("disabledReason.noVersionHistory")
    );
    let restricted = PathSandbox::confined(
        vec![read_root.to_path_buf()],
        vec![write_root.to_path_buf()],
    );
    assert!(resolve_version_store(profile, &restricted).is_none());
}

fn run_bridge_commands<F, R>(
    bridge: &mut ControlBridge,
    session: &mut EditorSession,
    profile_dir: &Path,
    instance_id: &str,
    client_fn: F,
) -> R
where
    F: FnOnce(&mut ControlClient) -> R + Send,
    R: Send,
{
    let addr = bridge.local_addr();
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let done_ref = &done;
        let handle = scope.spawn(move || {
            let mut client = ControlClient::connect_from_profile(addr, profile_dir, instance_id)
                .expect("connect ControlClient");
            let out = client_fn(&mut client);
            done_ref.store(true, Ordering::Release);
            out
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        while !done.load(Ordering::Acquire) && !handle.is_finished() {
            assert!(Instant::now() < deadline, "timed out pumping ControlBridge");
            if bridge.drain_pending(session) == 0 {
                thread::sleep(Duration::from_millis(1));
            }
        }
        bridge.drain_pending(session);
        handle.join().expect("ControlClient thread joined")
    })
}

fn verify_initial_auto_save_and_named_compare(
    bridge: &mut ControlBridge,
    state: &mut DocumentWindowState,
    contract_path: &Path,
) -> String {
    assert!(
        VersionHistoryPaneModel::from_session(&state.session)
            .items
            .is_empty()
    );

    let p0 = state.session.store().body().index().paragraphs()[0];
    let part_id = state.session.package().main_part_id().clone();
    let base_end = u32::try_from(final_body_text(&state.session).encode_utf16().count()).unwrap();
    state
        .session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: base_end,
            },
        ))
        .expect("move caret to end of baseline");

    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": " Draft v1." }),
    );
    let saved_path = execute_save_direct(state).expect("execute_save_direct succeeds");
    assert_eq!(
        fs::canonicalize(&saved_path).expect("canonical saved_path"),
        fs::canonicalize(contract_path).expect("canonical contract_path")
    );
    let _ = assert_keep_standard_docx(contract_path);

    let after_auto = VersionHistoryPaneModel::from_session(&state.session);
    assert_eq!(after_auto.items.len(), 1);
    assert_eq!(after_auto.items[0].kind, VersionKind::AutoSave);
    let versions_entries = fs::read_dir(state.profile.versions_dir())
        .expect("read profile versions dir")
        .count();
    assert!(versions_entries >= 1);

    let profile_dir = state.profile.root().to_path_buf();
    let instance_id = bridge.instance_id().to_owned();
    let named_req = SaveNamedVersionDialogState {
        label: "Milestone 1".to_owned(),
        validation_error: None,
    }
    .build_command(catalog(Locale::En))
    .expect("valid SaveNamedVersion request");

    let named_id = run_bridge_commands(
        bridge,
        &mut state.session,
        &profile_dir,
        &instance_id,
        |client| {
            let saved = client.execute(named_req).expect("saveNamed over TCP");
            assert_eq!(saved.data["version"]["kind"], "named");
            assert_eq!(saved.data["version"]["pinned"], true);
            let nid = saved.data["version"]["versionId"]
                .as_str()
                .expect("versionId")
                .to_owned();

            client
                .execute(CommandRequest::new(
                    cmd("edit.insertText"),
                    json!({ "text": " Latest amendment." }),
                ))
                .expect("edit over TCP");
            client
                .execute(CommandRequest::new(cmd("file.save"), json!({})))
                .expect("save over TCP");

            let cmp = client
                .execute(CommandRequest::new(
                    cmd("version.compareWithCurrent"),
                    json!({ "versionId": nid }),
                ))
                .expect("compareWithCurrent over TCP");
            assert_eq!(cmp.data["identical"], false);
            nid
        },
    );

    let cmp_pkg = state
        .session
        .take_pending_compare_package()
        .expect("version.compareWithCurrent queued pending package");
    assert!(read_tracking_settings(&cmp_pkg).track_revisions);
    assert!(
        !RevisionInventory::scan(&cmp_pkg)
            .expect("scan")
            .groups
            .is_empty()
    );
    let _ = assert_keep_standard_docx(contract_path);
    named_id
}

fn verify_tcp_compare_sandbox_and_restores(
    bridge: &mut ControlBridge,
    state: &mut DocumentWindowState,
    named_id: &str,
    read_root: &Path,
    outside_secret: &Path,
    outside_escape_out: &Path,
    contract_path: &Path,
) {
    let orig_path = read_root.join("compare-orig.docx");
    let rev_path = read_root.join("compare-rev.docx");
    fs::write(&orig_path, build_docx_bytes("Original clause")).expect("write orig");
    fs::write(&rev_path, build_docx_bytes("Revised clause")).expect("write rev");

    let cat = catalog(Locale::En);
    let valid_cmp = CompareDialogState {
        original_path: orig_path.to_string_lossy().into_owned(),
        revised_path: rev_path.to_string_lossy().into_owned(),
        author: "Comparator".to_owned(),
        ..CompareDialogState::default()
    }
    .build_command(cat)
    .expect("valid compare command");
    let blocked_read_cmp = CompareDialogState {
        original_path: orig_path.to_string_lossy().into_owned(),
        revised_path: outside_secret.to_string_lossy().into_owned(),
        ..CompareDialogState::default()
    }
    .build_command(cat)
    .expect("out-of-root read compare request");
    let blocked_write_cmp = CommandRequest::new(
        cmd("compare.documents"),
        json!({
            "originalPath": orig_path.to_string_lossy(),
            "revisedPath": rev_path.to_string_lossy(),
            "outputPath": outside_escape_out.to_string_lossy(),
        }),
    );

    let profile_dir = state.profile.root().to_path_buf();
    let instance_id = bridge.instance_id().to_owned();
    let latest_text = final_body_text(&state.session);
    let latest_digest = semantic_digest(state.session.package());

    let blocked_read_direct = blocked_read_cmp.clone();
    let blocked_write_direct = blocked_write_cmp.clone();
    run_bridge_commands(
        bridge,
        &mut state.session,
        &profile_dir,
        &instance_id,
        |client| {
            let ok_cmp = client.execute(valid_cmp).expect("in-root compare succeeds");
            assert_eq!(ok_cmp.data["identical"], false);
            let read_err = client
                .execute(blocked_read_cmp)
                .expect_err("out-of-root read must fail");
            assert_eq!(read_err.control_error_code(), ControlErrorCode::Rejected);
            let write_err = client
                .execute(blocked_write_cmp)
                .expect_err("out-of-root write must fail");
            assert_eq!(write_err.control_error_code(), ControlErrorCode::Rejected);
        },
    );
    assert!(matches!(
        state.session.execute_command(blocked_read_direct),
        Err(CommandError::SandboxViolation(_))
    ));
    assert!(matches!(
        state.session.execute_command(blocked_write_direct),
        Err(CommandError::SandboxViolation(_))
    ));
    assert!(!outside_escape_out.exists());
    let doc_cmp_pkg = state
        .session
        .take_pending_compare_package()
        .expect("compare.documents queued pending redline");
    assert!(read_tracking_settings(&doc_cmp_pkg).track_revisions);

    // version.restoreAsCopy leaves active document and source_path completely untouched.
    run_bridge_commands(
        bridge,
        &mut state.session,
        &profile_dir,
        &instance_id,
        |client| {
            client
                .execute(CommandRequest::new(
                    cmd("version.restoreAsCopy"),
                    json!({ "versionId": named_id }),
                ))
                .expect("restoreAsCopy over TCP");
        },
    );
    assert_eq!(final_body_text(&state.session), latest_text);
    assert_eq!(
        state
            .session
            .lifecycle()
            .source_path
            .as_deref()
            .and_then(|p| fs::canonicalize(p).ok()),
        Some(fs::canonicalize(contract_path).expect("canonical contract_path"))
    );
    let copy_pkg = state
        .session
        .take_pending_compare_package()
        .expect("restoreAsCopy queued untitled copy package");
    let copy_p0 = find_element_in_part(
        copy_pkg.main_part(),
        copy_pkg.main_part().root.children[0]
            .as_element()
            .and_then(|b| b.children.first())
            .and_then(|c| c.as_element())
            .expect("copy para")
            .id,
    )
    .expect("copy p0");
    assert_eq!(
        project_final_paragraph_text(copy_p0),
        "Baseline clause. Draft v1."
    );

    // version.restoreIntoCurrent creates PreRestore snapshot and reverts active doc, then restores back.
    let pre_restore_id = run_bridge_commands(
        bridge,
        &mut state.session,
        &profile_dir,
        &instance_id,
        |client| {
            let restored = client
                .execute(CommandRequest::new(
                    cmd("version.restoreIntoCurrent"),
                    json!({ "versionId": named_id }),
                ))
                .expect("restoreIntoCurrent over TCP");
            assert_eq!(restored.data["safetySnapshot"]["kind"], "preRestore");
            restored.data["safetySnapshot"]["versionId"]
                .as_str()
                .expect("safetySnapshot versionId")
                .to_owned()
        },
    );
    assert_eq!(
        final_body_text(&state.session),
        "Baseline clause. Draft v1."
    );
    execute_save_direct(state).expect("save reverted state");
    let _ = assert_keep_standard_docx(contract_path);

    let after_restore_model = VersionHistoryPaneModel::from_session(&state.session);
    assert!(
        after_restore_model
            .items
            .iter()
            .any(|i| i.kind == VersionKind::PreRestore)
    );

    run_bridge_commands(
        bridge,
        &mut state.session,
        &profile_dir,
        &instance_id,
        |client| {
            client
                .execute(CommandRequest::new(
                    cmd("version.restoreIntoCurrent"),
                    json!({ "versionId": pre_restore_id }),
                ))
                .expect("restore PreRestore back to latest edits");
        },
    );
    assert_eq!(final_body_text(&state.session), latest_text);
    assert_eq!(semantic_digest(state.session.package()), latest_digest);
    execute_save_direct(state).expect("save restored-back state");
    let final_pkg = assert_keep_standard_docx(contract_path);
    assert_eq!(semantic_digest(&final_pkg), latest_digest);
}

#[test]
fn compare_documents_and_keep_standard_version_history_over_sandboxed_tcp_control() {
    let root = TempDirGuard::new("tcp-compare-ver");
    let profile = ProfilePaths::from_root(root.path().join("profile"));
    let settings = profile.ensure_initialized().expect("init profile");
    let read_root = root.path().join("ro");
    let write_root = root.path().join("rw");
    let outside_dir = root.path().join("outside");
    fs::create_dir_all(&read_root).expect("mkdir read_root");
    fs::create_dir_all(&write_root).expect("mkdir write_root");
    fs::create_dir_all(&outside_dir).expect("mkdir outside_dir");

    verify_sandbox_blocks_unlisted_versions_dir(&profile, &settings, &read_root, &write_root);

    let contract_path = write_root.join("contract.docx");
    let outside_secret = outside_dir.join("outside-secret.docx");
    let outside_escape_out = write_root
        .join("..")
        .join("outside")
        .join("escaped-redline.docx");
    fs::write(&contract_path, build_docx_bytes("Baseline clause.")).expect("seed contract");
    fs::write(&outside_secret, build_docx_bytes("Forbidden")).expect("seed outside");

    let cli = parse_cli_args([
        "rocx".to_owned(),
        "--profile-dir".to_owned(),
        profile.root().to_string_lossy().into_owned(),
        "--automation-read-root".to_owned(),
        read_root.to_string_lossy().into_owned(),
        "--automation-read-root".to_owned(),
        write_root.to_string_lossy().into_owned(),
        "--automation-write-root".to_owned(),
        write_root.to_string_lossy().into_owned(),
        "--automation-write-root".to_owned(),
        profile.versions_dir().to_string_lossy().into_owned(),
        "--control-instance".to_owned(),
        "m8-review-tcp".to_owned(),
        contract_path.to_string_lossy().into_owned(),
    ])
    .expect("parse confined CLI");

    let startup =
        load_startup_session(&cli, &profile, &settings).expect("startup confined session");
    assert!(startup.sandbox_active);
    assert!(startup.session.version_store().is_some());
    let mut state = DocumentWindowState::from_startup(
        startup.session,
        profile.clone(),
        settings,
        startup.template_update,
        startup.sandbox_active,
    );

    let mut bridge =
        ControlBridge::start(profile.root().to_path_buf(), 0, "m8-review-tcp".to_owned())
            .expect("start ControlBridge");
    assert_eq!(bridge.local_addr().ip(), Ipv4Addr::LOCALHOST);
    let key_path = bridge.key_path().to_path_buf();
    assert!(key_path.exists());

    let named_id =
        verify_initial_auto_save_and_named_compare(&mut bridge, &mut state, &contract_path);
    verify_tcp_compare_sandbox_and_restores(
        &mut bridge,
        &mut state,
        &named_id,
        &read_root,
        &outside_secret,
        &outside_escape_out,
        &contract_path,
    );

    bridge.shutdown();
    assert!(
        !key_path.exists(),
        "ControlBridge shutdown removes control key"
    );
}

fn assert_non_missing_text(text: &str, key: &str, locale: Locale) {
    assert!(
        !text.trim().is_empty() && !text.starts_with("??"),
        "missing or empty i18n `{key}` for locale `{}`: `{text}`",
        locale.bcp47_tag()
    );
}

fn assert_locale_ribbon_and_classic_keys(state: &DocumentWindowState, locale: Locale) {
    let cat = catalog(locale);
    for tab_def in RIBBON_TABS {
        assert_non_missing_text(&cat.translate(tab_def.label_key), tab_def.label_key, locale);
        for grp in tab_def.groups {
            assert_non_missing_text(&cat.translate(grp.label_key), grp.label_key, locale);
        }
    }
    for tab in visible_ribbon_tabs(&state.session, &state.chrome) {
        assert_non_missing_text(&tab.label, tab.id, locale);
        for group in &tab.groups {
            assert_non_missing_text(&group.label, group.id, locale);
            for slot in &group.slots {
                assert_non_missing_text(&slot.label, slot.descriptor.id, locale);
                assert_non_missing_text(&slot_tooltip_text(slot), slot.descriptor.id, locale);
                let _ = slot_icon(slot.descriptor.id);
            }
        }
    }

    let menus = visible_classic_menus(&state.session, &state.chrome);
    assert_eq!(menus.len(), CLASSIC_MENUS.len());
    for menu in &menus {
        assert_non_missing_text(&menu.label, menu.id, locale);
    }
    let toolbars = visible_classic_toolbars(&state.session, &state.chrome);
    assert_eq!(toolbars.len(), CLASSIC_TOOLBARS.len());
    for tb in &toolbars {
        assert_non_missing_text(&tb.label, tb.id, locale);
        for slot in &tb.slots {
            assert_non_missing_text(&slot.label, slot.descriptor.id, locale);
        }
    }
    for key in all_classic_menu_label_keys() {
        assert_non_missing_text(&cat.translate(key), key, locale);
    }
    for (_, _, label) in markup_mode_presets(cat) {
        assert_non_missing_text(&label, "markup_mode_presets", locale);
    }
}

fn assert_locale_panes_and_dialogs(state: &DocumentWindowState, locale: Locale) {
    let cat = catalog(locale);
    for &key in all_review_pane_i18n_keys() {
        assert!(cat.get(key).is_some(), "missing key `{key}` in {locale:?}");
        if key == "review.replyCount" {
            let formatted = cat
                .format(key, &[("count", "2")])
                .expect("format replyCount");
            assert_non_missing_text(&formatted, key, locale);
        } else {
            assert_non_missing_text(&cat.translate(key), key, locale);
        }
    }

    let en = catalog(Locale::En);
    for &key in all_version_and_compare_i18n_keys() {
        assert!(cat.get(key).is_some(), "missing key `{key}` in {locale:?}");
        let translated = cat.translate(key);
        assert_non_missing_text(&translated, key, locale);
        if locale != Locale::En {
            assert_ne!(
                translated,
                en.translate(key),
                "untranslated `{key}` in {locale:?}"
            );
        }
    }

    for kind in [
        ActiveDialog::CompareDocuments,
        ActiveDialog::SaveNamedVersion,
    ] {
        assert_non_missing_text(&dialog_title_for_kind(&kind, cat), "dialog_title", locale);
    }
    let cmp_err = CompareDialogState::default()
        .build_command(cat)
        .expect_err("empty CompareDialogState fails");
    assert_non_missing_text(&cmp_err, "compare.empty", locale);
    let ver_err = SaveNamedVersionDialogState::default()
        .build_command(cat)
        .expect_err("empty SaveNamedVersionDialogState fails");
    assert_non_missing_text(&ver_err, "version.empty", locale);

    let comments_model = CommentsPaneModel::from_session(&state.session, None);
    if let Some(reason) = comments_model.disabled_reason.as_deref() {
        assert_non_missing_text(reason, "comments_model.disabled_reason", locale);
    }
    let rev_model = ReviewingPaneModel::from_session(&state.session);
    for item in &rev_model.items {
        assert_non_missing_text(&item.story_badge, "reviewing.story_badge", locale);
        assert_non_missing_text(
            &cat.translate(item.kind_label_key),
            item.kind_label_key,
            locale,
        );
    }
    let ver_model = VersionHistoryPaneModel::from_session(&state.session);
    if let Some(reason) = ver_model.disabled_reason.as_deref() {
        assert_non_missing_text(reason, "version_model.disabled_reason", locale);
    }
    for banner in collect_document_banners(state, &[]) {
        assert_non_missing_text(&banner.message, "banner.message", locale);
    }
}

fn assert_rtl_dividers_and_balloons(state: &mut DocumentWindowState) {
    assert_eq!(
        SidePaneLogicalDividerEdge::for_panel(ActivePanel::None),
        None
    );
    assert_eq!(
        SidePaneLogicalDividerEdge::for_panel(ActivePanel::Navigation),
        Some(SidePaneLogicalDividerEdge::End)
    );
    for end_docked in [
        ActivePanel::Styles,
        ActivePanel::StyleInspector,
        ActivePanel::Comments,
        ActivePanel::Reviewing,
        ActivePanel::VersionHistory,
        ActivePanel::ImageSettings,
    ] {
        assert_eq!(
            SidePaneLogicalDividerEdge::for_panel(end_docked),
            Some(SidePaneLogicalDividerEdge::Start)
        );
    }

    let mut cb = NoopChromeCallbacks;
    let res = HostChromeRouter::activate_slot(
        state,
        "review.markup_mode",
        Some(json!("allMarkup")),
        &mut cb,
    );
    assert!(matches!(res, ChromeActivationResult::Executed { .. }));
    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": "RTL balloon anchor" }),
    );
    exec(
        &mut state.session,
        "comment.create",
        json!({ "text": "Mirror check" }),
    );
    let layout = state.session.ensure_layout().expect("layout").clone();
    let geom = DocumentViewportGeometry::from_layout(&layout, 1280.0, 1.0, 1.0);
    let threads =
        CommentService::list_threads(state.session.package(), Some(&layout)).expect("threads");
    let anchors: Vec<(usize, PageCommentAnchor)> = layout
        .pages
        .iter()
        .flat_map(|p| {
            p.comment_anchors
                .iter()
                .cloned()
                .map(move |a| (p.page_index, a))
        })
        .collect();

    for (loc, expected_tag) in [(Locale::Ar, "ar"), (Locale::He, "he")] {
        exec(
            &mut state.session,
            "view.set_locale",
            json!({ "locale": expected_tag }),
        );
        assert_eq!(state.session.locale(), loc);
        assert_eq!(state.session.direction(), TextDirection::Rtl);

        let mut bar = ClassicMenuBarState::default();
        assert_eq!(bar.menu_count, 10);
        assert_eq!(bar.handle_key("f10", true), MenuBarNavOutcome::FocusMenu(0));
        assert_eq!(
            bar.handle_key("left", true),
            MenuBarNavOutcome::FocusMenu(1)
        );
        assert_eq!(
            bar.handle_key("right", true),
            MenuBarNavOutcome::FocusMenu(0)
        );

        let rtl_balloons = layout_margin_comment_balloons(
            &threads,
            &anchors,
            &geom,
            MarkupViewMode::AllMarkup,
            &MarkupFilter::default(),
            None,
            state.session.direction().is_rtl(),
        );
        assert_eq!(rtl_balloons.len(), 1);
        let page0 = geom.page_screen_rect(0).expect("page 0");
        assert!(rtl_balloons[0].card_x_px + rtl_balloons[0].card_width_px < page0.screen_x_px);
    }
}

#[test]
fn all_15_locales_and_rtl_cover_every_m8_review_chrome_pane_and_dialog_key() {
    assert_eq!(Locale::ALL.len(), 34);
    let (_guard, mut state) = create_window_state("15-locales-rtl");
    state.chrome.show_classic_reviewing_toolbar = true;
    exec(
        &mut state.session,
        "review.toggleTrackChanges",
        json!({ "enabled": true }),
    );
    exec(
        &mut state.session,
        "edit.insertText",
        json!({ "text": "Tracked" }),
    );

    for locale in Locale::ALL {
        exec(
            &mut state.session,
            "view.set_locale",
            json!({ "locale": locale.bcp47_tag() }),
        );
        assert_locale_ribbon_and_classic_keys(&state, locale);
        assert_locale_panes_and_dialogs(&state, locale);
    }

    assert_rtl_dividers_and_balloons(&mut state);
}
