//! Missing-font substitution scanner and non-blocking document info/trust banners.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Colorize as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    Context, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, transparent_white,
};
use rocx_contracts::{MarkupViewMode, NodeId, PartId};
use rocx_fonts::{
    FontFallbackSpec, FontRegistry, FontResolveQuery, FontWeight, segment_paragraph_runs,
};
use rocx_i18n::{Catalog, Locale, catalog};
use rocx_layout::walker::InlineToken;
use rocx_layout::{
    BlockBox, CompatibilityProfile, DocumentLayout, StyleCascade, ThemeCatalog,
    walk_paragraph_inlines,
};
use rocx_sandbox::{RetryTier, SandboxFailureKind};
use rocx_store::{OoxmlElement, OoxmlPackage, TemplateUpdateOutcome, read_tracking_settings};

use crate::chrome_router::{ChromeActivationResult, HostChromeRouter, NoopChromeCallbacks};
use crate::limits::MAX_FONT_WARNING_FAMILIES;
use crate::state::{ActiveDialog, DocumentWindowState, PendingSandboxRetry};
use crate::ui::AppWorkspaceView;

/// Severity tone for non-blocking workspace banners rendered above the viewport.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerTone {
    Info = 0,
    Warning = 1,
    Error = 2,
}

/// Stable identifier categorizing each non-blocking workspace banner.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BannerKind {
    MissingFonts = 0,
    TrackedChanges = 1,
    TemplateConsent = 2,
    TemplateBlocked = 3,
    LossyImport = 4,
    ImportWarnings = 5,
    VersioningWarning = 6,
    SandboxLoadFailed = 7,
}

/// Actionable button metadata attached to a [`DocumentBanner`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerAction {
    pub label: String,
    pub slot_id: &'static str,
    pub payload: Option<serde_json::Value>,
    pub primary: bool,
}

/// Non-blocking banner item computed from `DocumentWindowState` and `DocumentLayout`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentBanner {
    pub kind: BannerKind,
    pub tone: BannerTone,
    pub message: String,
    pub primary_action: Option<BannerAction>,
    pub secondary_action: Option<BannerAction>,
    pub dismissible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParagraphScanTarget {
    part_id: PartId,
    paragraph_id: NodeId,
    style_id: Option<Arc<str>>,
    is_rtl: bool,
}

/// Scans laid-out paragraphs, headers, footers, footnotes, endnotes, and watermarks for
/// unavailable fonts, ignoring exact/OS matches and bundled Word metric twins.
#[must_use]
pub fn detect_missing_fonts(
    pkg: &OoxmlPackage,
    layout: &DocumentLayout,
    fonts: &FontRegistry,
) -> Vec<String> {
    let mut para_targets: BTreeMap<(PartId, NodeId), ParagraphScanTarget> = BTreeMap::new();
    let mut watermark_families: BTreeSet<String> = BTreeSet::new();

    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            collect_block_paragraphs(&col.blocks, &mut para_targets, 0);
        }
        for hdr in page.headers.iter() {
            collect_block_paragraphs(&hdr.blocks, &mut para_targets, 0);
        }
        for ftr in page.footers.iter() {
            collect_block_paragraphs(&ftr.blocks, &mut para_targets, 0);
        }
        collect_block_paragraphs(&page.footnotes, &mut para_targets, 0);
        collect_block_paragraphs(&page.endnotes, &mut para_targets, 0);
        for wm in page.watermarks.iter() {
            let trimmed = wm.font_family.trim();
            if !trimmed.is_empty() {
                watermark_families.insert(trimmed.to_owned());
            }
        }
    }

    let mut needed_ids_by_part: BTreeMap<PartId, BTreeSet<NodeId>> = BTreeMap::new();
    for target in para_targets.values() {
        needed_ids_by_part
            .entry(target.part_id.clone())
            .or_default()
            .insert(target.paragraph_id);
    }

    let mut elem_index: BTreeMap<(PartId, NodeId), &OoxmlElement> = BTreeMap::new();
    for (part_id, wanted_ids) in &needed_ids_by_part {
        if let Some(part) = pkg.part(part_id) {
            index_target_elements(&part.root, part_id, wanted_ids, &mut elem_index, 0);
        }
    }

    let theme = ThemeCatalog::from_package(pkg);
    let compat = CompatibilityProfile::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);
    let mut missing: BTreeSet<String> = BTreeSet::new();

    for (key, target) in &para_targets {
        if missing.len() >= MAX_FONT_WARNING_FAMILIES {
            break;
        }
        let Some(para_elem) = elem_index.get(key) else {
            continue;
        };
        scan_paragraph_fonts(pkg, &cascade, target, para_elem, fonts, &mut missing);
    }

    for family in &watermark_families {
        if missing.len() >= MAX_FONT_WARNING_FAMILIES {
            break;
        }
        check_family_available(family, FontWeight::NORMAL, false, fonts, &mut missing);
    }

    missing.into_iter().collect()
}

fn collect_block_paragraphs(
    blocks: &[BlockBox],
    out: &mut BTreeMap<(PartId, NodeId), ParagraphScanTarget>,
    depth: usize,
) {
    if depth >= 16 {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(p) => {
                out.entry((p.part_id.clone(), p.paragraph_id))
                    .or_insert_with(|| ParagraphScanTarget {
                        part_id: p.part_id.clone(),
                        paragraph_id: p.paragraph_id,
                        style_id: p.style_id.clone(),
                        is_rtl: p.is_rtl,
                    });
            }
            BlockBox::Table(tbl) => {
                for row in tbl.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_block_paragraphs(&cell.blocks, out, depth + 1);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn index_target_elements<'a>(
    elem: &'a OoxmlElement,
    part_id: &PartId,
    wanted: &BTreeSet<NodeId>,
    out: &mut BTreeMap<(PartId, NodeId), &'a OoxmlElement>,
    depth: usize,
) {
    if wanted.contains(&elem.id) {
        out.insert((part_id.clone(), elem.id), elem);
    }
    if depth >= 256 {
        return;
    }
    for child in &elem.children {
        if let Some(child_elem) = child.as_element() {
            index_target_elements(child_elem, part_id, wanted, out, depth + 1);
        }
    }
}

fn scan_paragraph_fonts(
    pkg: &OoxmlPackage,
    cascade: &StyleCascade,
    target: &ParagraphScanTarget,
    para_elem: &OoxmlElement,
    fonts: &FontRegistry,
    missing: &mut BTreeSet<String>,
) {
    let direct_p_pr = para_elem
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("pPr"));
    let para_style =
        cascade.resolve_paragraph(target.style_id.as_deref(), direct_p_pr.map(|v| &**v), None);
    let walked = walk_paragraph_inlines(pkg, &target.part_id, cascade, &para_style, para_elem);

    for token in walked.tokens {
        let InlineToken::Text {
            text,
            style,
            vanish,
            ..
        } = token
        else {
            continue;
        };
        if vanish || text.is_empty() {
            continue;
        }
        let font_spec = FontFallbackSpec {
            ascii: style.font_family.as_deref(),
            h_ansi: style.font_family.as_deref(),
            east_asia: style.font_family_east_asia.as_deref(),
            cs: style.font_family_cs(),
            hint: None,
        };
        let weight = if style.is_bold() {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        };
        let italic = style.is_italic();
        for seg in segment_paragraph_runs(&text, target.is_rtl, &font_spec) {
            if missing.len() >= MAX_FONT_WARNING_FAMILIES {
                return;
            }
            check_family_available(&seg.resolved_family, weight, italic, fonts, missing);
        }
    }
}

fn check_family_available(
    family: &str,
    weight: FontWeight,
    italic: bool,
    fonts: &FontRegistry,
    missing: &mut BTreeSet<String>,
) {
    let trimmed = family.trim();
    if trimmed.is_empty() {
        return;
    }
    if missing
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(trimmed))
    {
        return;
    }
    let query = FontResolveQuery {
        family: trimmed,
        weight,
        italic,
        fallback_chain: &[],
    };
    if fonts.resolve(&query).is_none() {
        missing.insert(trimmed.to_owned());
    }
}

/// Formats missing font names using `editor.fontSubstitutionNotice`.
#[must_use]
pub fn format_missing_fonts_banner(locale: Locale, missing_fonts: &[String]) -> Option<String> {
    if missing_fonts.is_empty() {
        return None;
    }
    let mut joined = missing_fonts
        .iter()
        .take(MAX_FONT_WARNING_FAMILIES)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if joined.len() > 1024 {
        let mut end = 1020;
        while !joined.is_char_boundary(end) {
            end -= 1;
        }
        joined.truncate(end);
        joined.push_str("...");
    }
    let cat = catalog(locale);
    Some(
        cat.format("editor.fontSubstitutionNotice", &[("fonts", &joined)])
            .unwrap_or_else(|_| format!("Substituted fonts: {joined}")),
    )
}

fn truncate_banner_param(value: &str) -> &str {
    const MAX_PARAM_BYTES: usize = 512;
    if value.len() <= MAX_PARAM_BYTES {
        return value;
    }
    let mut end = MAX_PARAM_BYTES;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

fn format_banner_key(cat: &Catalog, key: &str, params: &[(&str, &str)]) -> String {
    let bounded: Vec<(&str, &str)> = params
        .iter()
        .map(|(k, v)| (*k, truncate_banner_param(v)))
        .collect();
    cat.format(key, &bounded)
        .unwrap_or_else(|_| cat.translate(key))
}

fn markup_mode_label_key(mode: MarkupViewMode) -> &'static str {
    match mode {
        MarkupViewMode::AllMarkup => "review.allMarkup",
        MarkupViewMode::SimpleMarkup => "review.simpleMarkup",
        MarkupViewMode::NoMarkup => "review.noMarkup",
        MarkupViewMode::Original => "review.original",
    }
}

fn build_sandbox_failure_banner(retry: &PendingSandboxRetry, cat: &Catalog) -> DocumentBanner {
    let fallback_name = cat.translate("banners.importedDocumentName");
    let name = retry
        .path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&fallback_name);
    let detail = truncate_banner_param(&retry.detail);
    let message_key = match retry.kind {
        SandboxFailureKind::TimedOut => "banners.sandboxLoadTimeout",
        SandboxFailureKind::MemoryLimitExceeded => "banners.sandboxLoadMemory",
        SandboxFailureKind::SandboxUnavailable => "banners.sandboxLoadUnavailable",
        SandboxFailureKind::WorkerCrashed
        | SandboxFailureKind::ProtocolViolation
        | SandboxFailureKind::Cancelled
        | SandboxFailureKind::WorkerIoError => "banners.sandboxLoadCrashed",
    };
    let make_action = |key: &str, slot_id: &'static str, primary: bool| BannerAction {
        label: cat.translate(key),
        slot_id,
        payload: None,
        primary,
    };
    let (primary_action, secondary_action) = match retry.kind {
        SandboxFailureKind::TimedOut | SandboxFailureKind::MemoryLimitExceeded => {
            let primary = if retry.last_tier == RetryTier::Standard {
                make_action(
                    "banners.sandboxRetryHigherLimits",
                    "sandbox.retryHigherLimits",
                    true,
                )
            } else {
                make_action("banners.sandboxRetry", "sandbox.retry", true)
            };
            let secondary = (!retry.skip_embedded_media).then(|| {
                make_action(
                    "banners.sandboxRetrySkipMedia",
                    "sandbox.retrySkipMedia",
                    false,
                )
            });
            (Some(primary), secondary)
        }
        SandboxFailureKind::WorkerCrashed | SandboxFailureKind::ProtocolViolation => {
            if !retry.skip_embedded_media {
                (
                    Some(make_action(
                        "banners.sandboxRetrySkipMedia",
                        "sandbox.retrySkipMedia",
                        true,
                    )),
                    Some(make_action("banners.sandboxRetry", "sandbox.retry", false)),
                )
            } else {
                (
                    Some(make_action("banners.sandboxRetry", "sandbox.retry", true)),
                    None,
                )
            }
        }
        SandboxFailureKind::SandboxUnavailable
        | SandboxFailureKind::Cancelled
        | SandboxFailureKind::WorkerIoError => (
            Some(make_action("banners.sandboxRetry", "sandbox.retry", true)),
            None,
        ),
    };

    DocumentBanner {
        kind: BannerKind::SandboxLoadFailed,
        tone: BannerTone::Error,
        message: format_banner_key(cat, message_key, &[("name", name), ("detail", detail)]),
        primary_action,
        secondary_action,
        dismissible: true,
    }
}

fn append_tracked_and_versioning_banners(
    state: &DocumentWindowState,
    cat: &Catalog,
    banners: &mut Vec<DocumentBanner>,
) {
    let dismissed = state.dismissed_banners;
    if !dismissed.tracked_changes {
        let tracking = read_tracking_settings(state.session.package());
        if tracking.restricted_to_tracked_changes || tracking.track_revisions {
            let mode_label = cat.translate(markup_mode_label_key(state.session.markup_mode()));
            let display_label = cat.translate("review.displayForReview");
            let msg = if tracking.restricted_to_tracked_changes {
                format!(
                    "{} ({display_label}: {mode_label})",
                    cat.translate("disabledReason.trackedOnly")
                )
            } else {
                format!(
                    "{} — {display_label}: {mode_label}",
                    cat.translate("review.trackChanges")
                )
            };
            banners.push(DocumentBanner {
                kind: BannerKind::TrackedChanges,
                tone: BannerTone::Info,
                message: msg,
                primary_action: None,
                secondary_action: None,
                dismissible: true,
            });
        }
    }

    if !dismissed.versioning_warning
        && let Some(warning) = state.session.last_versioning_warning()
    {
        banners.push(DocumentBanner {
            kind: BannerKind::VersioningWarning,
            tone: BannerTone::Warning,
            message: format!(
                "{}: {}",
                cat.translate("versionHistory.title"),
                truncate_banner_param(warning)
            ),
            primary_action: None,
            secondary_action: None,
            dismissible: true,
        });
    }
}

/// Collects active, non-dismissed banners (Missing Fonts, Phase 2 Tracked Changes, local
/// Version History warnings, Call 2 `<w:attachedTemplate>`, Call 4 Lossy `.md`/`.pdf` Save-As
/// reminder & import warnings).
#[must_use]
pub fn collect_document_banners(
    state: &DocumentWindowState,
    missing_fonts: &[String],
) -> Vec<DocumentBanner> {
    let locale = state.session.locale();
    let cat = catalog(locale);
    let dismissed = state.dismissed_banners;
    let mut banners = Vec::new();

    if !dismissed.sandbox_load_failed
        && let Some(retry) = &state.pending_sandbox_retry
    {
        banners.push(build_sandbox_failure_banner(retry, cat));
    }

    if !dismissed.template_blocked
        && let TemplateUpdateOutcome::Blocked {
            raw_target, reason, ..
        } = &state.template_update
    {
        banners.push(DocumentBanner {
            kind: BannerKind::TemplateBlocked,
            tone: BannerTone::Warning,
            message: format_banner_key(
                cat,
                "banners.templateBlocked",
                &[("target", raw_target), ("reason", reason)],
            ),
            primary_action: None,
            secondary_action: None,
            dismissible: true,
        });
    }

    if !dismissed.template_consent
        && let TemplateUpdateOutcome::RequiresUserConsent { raw_target, .. } =
            &state.template_update
    {
        banners.push(DocumentBanner {
            kind: BannerKind::TemplateConsent,
            tone: BannerTone::Warning,
            message: format_banner_key(cat, "banners.templateConsent", &[("target", raw_target)]),
            primary_action: Some(BannerAction {
                label: cat.translate("banners.updateStyles"),
                slot_id: "file.updateAttachedTemplate",
                payload: Some(serde_json::json!({ "confirm": true })),
                primary: true,
            }),
            secondary_action: None,
            dismissible: true,
        });
    }

    append_tracked_and_versioning_banners(state, cat, &mut banners);

    let lifecycle = state.session.lifecycle();
    if !dismissed.lossy_import && lifecycle.lossy_source {
        let fallback_name = cat.translate("banners.importedDocumentName");
        let name = lifecycle.display_name.as_deref().unwrap_or(&fallback_name);
        banners.push(DocumentBanner {
            kind: BannerKind::LossyImport,
            tone: BannerTone::Warning,
            message: format_banner_key(cat, "banners.lossyImport", &[("name", name)]),
            primary_action: Some(BannerAction {
                label: cat.translate("desktop.fileSaveAs"),
                slot_id: "file.saveAs",
                payload: None,
                primary: true,
            }),
            secondary_action: None,
            dismissible: true,
        });
    }

    if !dismissed.import_warnings && !lifecycle.import_warnings.is_empty() {
        let count = lifecycle.import_warnings.len();
        use rocx_contracts::ImportWarningKind as Kind;
        let (priority, key) = lifecycle
            .import_warnings
            .iter()
            .map(|warning| match warning.kind {
                Kind::Repair => (0, "banners.importRepair"),
                Kind::Loss => (1, "banners.importLoss"),
                Kind::UnreadablePart => (2, "banners.importUnreadable"),
                Kind::Truncated => (3, "banners.importTruncated"),
            })
            .max_by_key(|(severity, _)| *severity)
            .expect("nonempty warnings");
        let summary = cat.translate(key);
        let first_msg = summary.as_str();
        let count_str = count.to_string();
        let message = if count == 1 {
            format_banner_key(
                cat,
                "banners.importWarningSingle",
                &[("message", first_msg)],
            )
        } else {
            format_banner_key(
                cat,
                "banners.importWarningMultiple",
                &[("count", &count_str), ("message", first_msg)],
            )
        };
        banners.push(DocumentBanner {
            kind: BannerKind::ImportWarnings,
            tone: if priority > 0 {
                BannerTone::Warning
            } else {
                BannerTone::Info
            },
            message,
            primary_action: Some(BannerAction {
                label: cat.translate("banners.details"),
                slot_id: "ui.openImportNotices",
                payload: None,
                primary: false,
            }),
            secondary_action: None,
            dismissible: true,
        });
    }

    if !dismissed.missing_fonts
        && let Some(message) = format_missing_fonts_banner(locale, missing_fonts)
    {
        banners.push(DocumentBanner {
            kind: BannerKind::MissingFonts,
            tone: BannerTone::Info,
            message,
            primary_action: None,
            secondary_action: None,
            dismissible: true,
        });
    }

    banners
}

/// Renders the vertical stack of non-blocking document info/trust banners above the viewport.
pub fn render_document_banners(
    banners: Vec<DocumentBanner>,
    locale: Locale,
    cx: &mut Context<AppWorkspaceView>,
) -> impl IntoElement {
    let mut stack = v_flex().flex_none().w_full();
    for banner in banners {
        stack = stack.child(render_single_banner(banner, locale, cx));
    }
    stack
}

fn render_banner_action_button(
    id_tag: &'static str,
    idx: usize,
    action: BannerAction,
    cx: &mut Context<AppWorkspaceView>,
) -> Button {
    let slot_id = action.slot_id;
    let payload = action.payload;
    let btn = Button::new((id_tag, idx));
    let btn = if action.primary {
        btn.small().primary()
    } else {
        btn.small().outline()
    };
    btn.label(action.label)
        .on_click(cx.listener(move |view, _, window, cx| {
            match slot_id {
                "sandbox.retryHigherLimits" => {
                    view.retry_pending_sandbox_open(RetryTier::Elevated, false, window, cx);
                    return;
                }
                "sandbox.retrySkipMedia" => {
                    let tier = view
                        .state
                        .pending_sandbox_retry
                        .as_ref()
                        .map_or(RetryTier::Standard, |r| r.last_tier);
                    view.retry_pending_sandbox_open(tier, true, window, cx);
                    return;
                }
                "sandbox.retry" => {
                    let (tier, skip_media) = view
                        .state
                        .pending_sandbox_retry
                        .as_ref()
                        .map_or((RetryTier::Standard, false), |r| {
                            (r.last_tier, r.skip_embedded_media)
                        });
                    view.retry_pending_sandbox_open(tier, skip_media, window, cx);
                    return;
                }
                "ui.openImportNotices" => {
                    view.open_dialog_for_kind(ActiveDialog::ImportNotices, window, cx);
                    return;
                }
                _ => {}
            }
            let mut cb = NoopChromeCallbacks;
            let res =
                HostChromeRouter::activate_slot(&mut view.state, slot_id, payload.clone(), &mut cb);
            if apply_banner_activation_outcome(&mut view.state, slot_id, &res) {
                view.invalidate_document_caches();
            }
            if let ChromeActivationResult::HostActionRequested { action, .. } = res {
                view.trigger_host_action(action, window, cx);
            }
            cx.notify();
        }))
}

fn render_single_banner(
    banner: DocumentBanner,
    locale: Locale,
    cx: &mut Context<AppWorkspaceView>,
) -> impl IntoElement {
    let cat = catalog(locale);
    let (accent, bg, border) = banner_colors(banner.tone, cx);
    let kind = banner.kind;
    let id_tag = match kind {
        BannerKind::MissingFonts => "banner-missing-fonts",
        BannerKind::TrackedChanges => "banner-tracked-changes",
        BannerKind::TemplateConsent => "banner-template-consent",
        BannerKind::TemplateBlocked => "banner-template-blocked",
        BannerKind::LossyImport => "banner-lossy-import",
        BannerKind::ImportWarnings => "banner-import-warnings",
        BannerKind::VersioningWarning => "banner-versioning-warning",
        BannerKind::SandboxLoadFailed => "banner-sandbox-load-failed",
    };

    let mut row = h_flex()
        .flex_row_dir(cx)
        .id(id_tag)
        .role(Role::Region)
        .aria_label(banner.message.clone())
        .w_full()
        .px_3()
        .py_1p5()
        .gap_2()
        .items_center()
        .justify_between()
        .bg(bg)
        .border_b_1()
        .border_color(border)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(accent)
                .child(banner.message),
        );

    let mut actions = h_flex().flex_row_dir(cx).flex_none().gap_1().items_center();
    if let Some(action) = banner.primary_action {
        actions = actions.child(render_banner_action_button(id_tag, 1usize, action, cx));
    }
    if let Some(action) = banner.secondary_action {
        actions = actions.child(render_banner_action_button(id_tag, 3usize, action, cx));
    }

    if banner.dismissible {
        let dismiss_label = if kind == BannerKind::TemplateConsent {
            cat.translate("banners.ignore")
        } else {
            cat.translate("common.dismiss")
        };
        actions = actions.child(
            Button::new((id_tag, 2usize))
                .small()
                .outline()
                .label(dismiss_label)
                .on_click(cx.listener(move |view, _, _, cx| {
                    dismiss_banner(&mut view.state, kind);
                    cx.notify();
                })),
        );
    }

    row = row.child(actions);
    row
}

fn apply_banner_activation_outcome(
    state: &mut DocumentWindowState,
    slot_id: &str,
    res: &ChromeActivationResult,
) -> bool {
    crate::ui::apply_chrome_activation_outcome(state, slot_id, res)
}

fn dismiss_banner(state: &mut DocumentWindowState, kind: BannerKind) {
    match kind {
        BannerKind::MissingFonts => state.dismissed_banners.missing_fonts = true,
        BannerKind::TrackedChanges => state.dismissed_banners.tracked_changes = true,
        BannerKind::TemplateConsent => state.dismissed_banners.template_consent = true,
        BannerKind::TemplateBlocked => state.dismissed_banners.template_blocked = true,
        BannerKind::LossyImport => state.dismissed_banners.lossy_import = true,
        BannerKind::ImportWarnings => state.dismissed_banners.import_warnings = true,
        BannerKind::VersioningWarning => state.dismissed_banners.versioning_warning = true,
        BannerKind::SandboxLoadFailed => {
            state.dismissed_banners.sandbox_load_failed = true;
            state.pending_sandbox_retry = None;
        }
    }
}

fn banner_colors(tone: BannerTone, cx: &Context<AppWorkspaceView>) -> (Hsla, Hsla, Hsla) {
    let base = match tone {
        BannerTone::Info => cx.theme().info,
        BannerTone::Warning => cx.theme().warning,
        BannerTone::Error => cx.theme().danger,
    };
    (
        cx.theme().foreground,
        base.mix_oklab(transparent_white(), 0.10),
        base.mix_oklab(transparent_white(), 0.35),
    )
}

#[cfg(test)]
mod tests;
