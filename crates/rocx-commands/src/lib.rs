#![forbid(unsafe_code)]

//! Layer 4 unified editor session, selection/caret/IME state, and command foundation.

pub mod clipboard;
pub mod commands;
pub mod control;
pub mod error;
pub mod host;
pub mod keymap;
pub mod limits;
mod markup_map;
pub mod policy;
pub mod regex_engine;
pub mod sandbox;
pub mod search;
pub mod selection;
pub mod session;
pub mod slots;
pub mod word_count;

pub use crate::error::CommandError;
pub use clipboard::{
    ClipboardPayload, PasteMode, export_selection_to_clipboard, import_clipboard_payload,
};
pub use commands::master_convert::{
    MasterConversionAssessment, MasterFolderLayout, PageBlockInfo, PlannedConversionPaths,
    PlannedSubdocPath, SplitStrategy, SuggestedSplit, assess_document_for_master_conversion,
    assess_document_for_master_conversion_opt, build_page_block_index, compute_splits_for_strategy,
    compute_splits_for_strategy_opt, derive_master_conversion_paths,
    derive_master_conversion_paths_with_overrides,
};
pub use commands::proofing::validate_loopback_languagetool_endpoint;
pub use commands::structure::{
    ImageCompressPlanOptions, ImageCompressPreview, active_header_footer_section_index,
    preview_image_compression,
};
pub use commands::styles::{
    SECTION_PAGE_PRESETS, SectionPagePresetInfo, THEME_PRESETS, ThemePresetInfo,
    find_section_page_preset, find_theme_preset,
};
pub use commands::{
    CanExecuteState, CommandMeta, CommandOutcome, CommandRegistry, CommandRequest,
    builtin_registry, validate_json_depth,
};
pub use control::{
    ControlClient, ControlResponse, ControlServer, ControlServerConfig, RemoteCanExecuteState,
    is_non_idempotent_command,
};
pub use host::{DocumentHost, HeadlessDocumentHost, HostClient, HostInbox, QueuedDocumentHost};
pub use keymap::{
    CustomKeymap, DEFAULT_SHORTCUTS, EffectiveShortcutEntry, KeyCode, KeyModifiers, KeyPlatform,
    MAX_CUSTOM_SHORTCUTS, ShortcutBinding, ShortcutConflict, ShortcutKeyChord, ShortcutOverride,
    format_chord, list_effective_shortcuts, lookup_shortcut, lookup_shortcut_with_overrides,
    shortcut_action_id,
};
pub use limits::{
    DEFAULT_HOST_QUEUE_CAPACITY, DEFAULT_QUERY_OUTLINE_ENTRIES, DEFAULT_QUERY_PARAGRAPHS,
    DEFAULT_QUERY_TABLE_CELLS, DEFAULT_QUERY_TABLES, DEFAULT_QUERY_TEXT_CHARS, DEFAULT_ZOOM,
    MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_HTML_DEPTH, MAX_CLIPBOARD_IMAGE_BYTES, MAX_CLIPBOARD_NODES,
    MAX_COMMAND_PARAMS_DEPTH, MAX_CONTROL_CONNECTIONS, MAX_DRAIN_PER_TICK, MAX_FIND_MATCHES,
    MAX_FIND_PATTERN_BYTES, MAX_HOST_QUEUE_CAPACITY, MAX_QUERY_OUTLINE_ENTRIES,
    MAX_QUERY_PARAGRAPHS, MAX_QUERY_RESPONSE_BYTES, MAX_QUERY_TABLE_CELLS, MAX_QUERY_TABLES,
    MAX_QUERY_TEXT_CHARS, MAX_REDACTION_MARKS, MAX_REQUEST_ID_BYTES, MAX_SEEN_REQUEST_IDS,
    MAX_SELECTED_TEXT_CHARS, MAX_ZOOM, MIN_ZOOM,
};
pub use policy::{AuditEvent, AuditEventKind, AuditSink, SessionPolicy};
pub use rocx_contracts::{
    DocumentCoreProperties, DocumentViewMode, EditorMode, FindMatchMode, FindScope, GridConfig,
    PageSpreadMode, PaneDockSide, PrintPreviewGrid, RulerTabAlignment, UiScale, UiThemePreference,
    VisualAidFlags, WordCountMethod,
};
pub use rocx_io::{
    ExportLossReport, MarkdownLossCategory, MarkdownSaveInspection, OdtLossCategory,
    OdtSaveInspection,
};
pub use sandbox::PathSandbox;
pub use search::{
    FindFormatFilter, FindMatch, FindOptions, ReplaceFormatSpec, ReplaceReport, WordCountStats,
    compute_selection_word_count, compute_word_count, find_all, find_next, replace_all,
    replace_match, word_count_with_method, word_count_with_options,
};
pub use selection::{
    CaretDirection, CaretMoveContext, CaretMoveUnit, DocumentSelection, OrderedSelection,
};
pub use session::{
    ActiveImeComposition, ChromeMode, DEFAULT_SPLIT_RATIO, DocumentLifecycleState, EditorSession,
    FormatPainterState, ImeCompositionState, MAX_SPLIT_RATIO, MIN_SPLIT_RATIO, SessionConfig,
    SessionSnapshot, StyleRedactedParagraph, TextCountSummary, compute_package_text_summary,
    compute_package_text_summary_with_method, resolve_redaction_rects_for_layout,
    resolve_redaction_rects_for_layout_with_style,
};
pub use slots::{
    CLASSIC_MENUS, CLASSIC_TOOLBARS, ClassicMenu, ClassicMenuItem, ClassicToolbar, ContextKind,
    DEFAULT_QAT_SLOTS, QAT_CUSTOMIZABLE_SLOTS, RIBBON_TABS, RibbonGroup, RibbonTab, SLOT_REGISTRY,
    SlotDescriptor, SlotDispatchKind, SlotShape, SlotState, context_is_active, execute_slot,
    sanitize_qat_slots, selected_drawing_is_barcode, selected_drawing_is_embedded_object,
    selected_drawing_is_media_or_ole, selected_drawing_is_shape, selected_drawing_is_smartart,
    slot_descriptor, slot_state,
};
pub use word_count::count_words_in_text;
