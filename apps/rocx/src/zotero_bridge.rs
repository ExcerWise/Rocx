//! Asynchronous background orchestration and transient UI state for Zotero integration.
//!
//! All HTTP calls and CSL batch formatting run on GPUI's background executor so the UI thread
//! never blocks. Results are discarded if a newer request generation or a different document ID
//! became active before completion.

use std::collections::BTreeMap;
use std::path::PathBuf;

use gpui_kit::Context;
use rocx_commands::CommandRequest;
use rocx_contracts::{
    CommandId, NodeId, SecretCredential, ZoteroBibOptions, ZoteroCitationCluster,
    ZoteroCitationItem, ZoteroCollectionSummary, ZoteroConfig, ZoteroConnectionState,
    ZoteroConnectionStatus, ZoteroDocumentCitationInfo, ZoteroDocumentPrefs, ZoteroGroupSummary,
    ZoteroItemSummary, ZoteroNoteType,
};
use rocx_store::{
    format_zotero_bibl_instruction, format_zotero_citation_instruction, read_zotero_document_prefs,
    scan_zotero_bibliographies, scan_zotero_citations,
};
use rocx_zotero::{
    CslStyleDescriptor, CslStyleRegistry, UreqZoteroTransport, ZoteroClient, ZoteroLibraryScope,
    ZoteroSearchQuery, extract_csl_year, format_csl_creators_display, format_document_citations,
};
use serde_json::{Value, json};

use crate::ui::AppWorkspaceView;

/// Side-pane browsing mode inside [`crate::state::ActivePanel::Zotero`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ZoteroPaneTab {
    #[default]
    Library,
    Document,
}

/// Transient, non-persisted Zotero UI state owned by the active desktop window.
#[derive(Debug, Clone, Default)]
pub struct ZoteroUiState {
    pub connection_status: Option<ZoteroConnectionStatus>,
    pub probing: bool,
    pub searching: bool,
    pub browsing: bool,
    pub refreshing: bool,
    pub pane_tab: ZoteroPaneTab,
    pub search_query: String,
    pub search_results: Vec<ZoteroItemSummary>,
    pub selected_group_id: Option<String>,
    pub selected_collection_key: Option<String>,
    pub collections: Vec<ZoteroCollectionSummary>,
    pub groups: Vec<ZoteroGroupSummary>,
    pub styles: Vec<CslStyleDescriptor>,
    pub style_filter: String,
    pub document_citations: Vec<ZoteroDocumentCitationInfo>,
    pub document_prefs: Option<ZoteroDocumentPrefs>,
    pub has_bibliography: bool,
    // Quick Citation Picker draft state
    pub editing_begin_fld_char_id: Option<NodeId>,
    pub cluster_items: Vec<ZoteroCitationItem>,
    pub selected_chip_index: Option<usize>,
    pub live_preview: String,
    // Document Preferences draft state
    pub prefs_style_id: String,
    pub prefs_locale: String,
    pub prefs_note_type: ZoteroNoteType,
    pub prefs_auto_abbr: bool,
    // Feedback & monotonic generation counters
    pub status_message: Option<String>,
    pub error_message: Option<String>,
    pub probe_gen: u64,
    pub search_gen: u64,
    pub browse_gen: u64,
    pub refresh_gen: u64,
}

impl ZoteroUiState {
    /// Clears transient draft cluster fields when closing the Quick Citation Picker.
    pub fn reset_citation_draft(&mut self) {
        self.editing_begin_fld_char_id = None;
        self.cluster_items.clear();
        self.selected_chip_index = None;
        self.live_preview.clear();
        self.error_message = None;
    }

    /// Recomputes the live formatted citation preview from `cluster_items`.
    pub fn recompute_preview(&mut self, cfg: &ZoteroConfig, profile_dir: Option<&std::path::Path>) {
        if self.cluster_items.is_empty() {
            self.live_preview.clear();
            return;
        }
        let style_id = self
            .document_prefs
            .as_ref()
            .map_or(cfg.default_style_id.as_str(), |p| p.style_id.as_str());
        let locale = self
            .document_prefs
            .as_ref()
            .map_or(cfg.default_locale.as_str(), |p| p.locale.as_str());
        let registry = CslStyleRegistry::from_config(cfg, profile_dir);
        let style = registry.resolve_style(style_id, locale);
        let cluster = ZoteroCitationCluster {
            citation_id: "preview".to_owned(),
            citation_items: self.cluster_items.clone(),
            ..ZoteroCitationCluster::default()
        };
        self.live_preview = format_document_citations(&[cluster], None, &style, locale)
            .ok()
            .and_then(|out| out.cluster_plain.into_iter().next())
            .unwrap_or_default();
    }
}

/// Snapshot captured on the UI thread before spawning a background refresh.
#[derive(Debug, Clone)]
pub struct RefreshSnapshot {
    pub doc_id: String,
    pub generation: u64,
    pub config: ZoteroConfig,
    pub api_key: Option<SecretCredential>,
    pub block_external_network: bool,
    pub profile_dir: Option<PathBuf>,
    pub prefs: ZoteroDocumentPrefs,
    pub citations: Vec<(u64, ZoteroCitationCluster)>,
    pub bib_options: Option<ZoteroBibOptions>,
    pub offline_only: bool,
}

/// Output produced by the background refresh task, ready to commit via `zotero.applyRefresh`.
#[derive(Debug, Clone)]
pub struct PreparedRefreshCommit {
    pub doc_id: String,
    pub generation: u64,
    pub payload: Value,
    pub updated_count: usize,
}

/// Checks whether a background refresh result still matches the active document and generation.
#[must_use]
pub fn is_refresh_result_current(
    expected_doc_id: &str,
    active_doc_id: &str,
    expected_gen: u64,
    active_gen: u64,
) -> bool {
    expected_doc_id == active_doc_id && expected_gen == active_gen
}

fn parse_scope_and_key(uri: &str) -> Option<(ZoteroLibraryScope, String)> {
    let key = ZoteroClient::<UreqZoteroTransport>::extract_item_key_from_uri(uri)?;
    if let Some((_, after_groups)) = uri.split_once("/groups/")
        && let Some((gid, _)) = after_groups.split_once("/items/")
    {
        let gid = gid.trim();
        if !gid.is_empty() && gid.bytes().all(|b| b.is_ascii_digit()) {
            return Some((ZoteroLibraryScope::Group(gid.to_owned()), key));
        }
    }
    Some((ZoteroLibraryScope::MyLibrary, key))
}

fn run_refresh_worker(snap: RefreshSnapshot) -> Result<PreparedRefreshCommit, String> {
    let mut fresh_items: BTreeMap<String, Value> = BTreeMap::new();
    if snap.config.enabled && !snap.offline_only {
        let mut keys_by_scope: BTreeMap<Option<String>, Vec<String>> = BTreeMap::new();
        for (_, cluster) in &snap.citations {
            for item in &cluster.citation_items {
                if let Some(uri) = item.uris.first()
                    && let Some((scope, key)) = parse_scope_and_key(uri)
                {
                    let gid = match scope {
                        ZoteroLibraryScope::MyLibrary => None,
                        ZoteroLibraryScope::Group(id) => Some(id),
                    };
                    let bucket = keys_by_scope.entry(gid).or_default();
                    if !bucket.contains(&key) {
                        bucket.push(key);
                    }
                }
            }
        }

        let client = ZoteroClient::new(
            snap.config.clone(),
            snap.api_key.clone(),
            snap.block_external_network,
            UreqZoteroTransport::new(),
        );
        for (gid, keys) in keys_by_scope {
            let scope = gid.map_or(ZoteroLibraryScope::MyLibrary, ZoteroLibraryScope::Group);
            if let Ok(fetched) = client.fetch_items_by_keys(&scope, &keys) {
                fresh_items.extend(fetched);
            }
        }
    }

    build_refresh_payload(snap, &fresh_items)
}

/// Builds the JSON payload for `zotero.applyRefresh` from a snapshot and optional fetched items.
pub fn build_refresh_payload(
    snap: RefreshSnapshot,
    fresh_items: &BTreeMap<String, Value>,
) -> Result<PreparedRefreshCommit, String> {
    let mut clusters: Vec<ZoteroCitationCluster> =
        snap.citations
            .iter()
            .map(|(_, cl)| {
                let mut next = cl.clone();
                for item in &mut next.citation_items {
                    if let Some(key) = item.uris.first().and_then(|u| {
                        ZoteroClient::<UreqZoteroTransport>::extract_item_key_from_uri(u)
                    }) && let Some(updated) = fresh_items.get(&key)
                    {
                        item.item_data = updated.clone();
                    }
                }
                next
            })
            .collect();

    let registry = CslStyleRegistry::from_config(&snap.config, snap.profile_dir.as_deref());
    let style = registry.resolve_style(&snap.prefs.style_id, &snap.prefs.locale);
    let output = format_document_citations(
        &clusters,
        snap.bib_options.as_ref(),
        &style,
        &snap.prefs.locale,
    )
    .map_err(|e| e.to_string())?;

    let mut citation_entries = Vec::with_capacity(snap.citations.len());
    for (idx, (begin_id, _)) in snap.citations.iter().enumerate() {
        let Some(runs) = output.cluster_runs.get(idx) else {
            continue;
        };
        let plain = output.cluster_plain.get(idx).cloned().unwrap_or_default();
        clusters[idx].plain_citation = plain.clone();
        clusters[idx].formatted_citation = plain;
        let instruction =
            format_zotero_citation_instruction(&clusters[idx]).map_err(|e| e.to_string())?;
        citation_entries.push(json!({
            "beginFldCharId": begin_id,
            "instruction": instruction,
            "runs": runs,
        }));
    }

    let mut payload = json!({ "citations": citation_entries });
    let mut updated_count = citation_entries.len();
    if let Some(opts) = &snap.bib_options {
        let _ = format_zotero_bibl_instruction(opts);
        payload["bibliography"] = serde_json::to_value(&output.bibliography).unwrap_or(Value::Null);
        updated_count += 1;
    }

    Ok(PreparedRefreshCommit {
        doc_id: snap.doc_id,
        generation: snap.generation,
        payload,
        updated_count,
    })
}

/// Refreshes the cached document citation list, preferences, and bibliography presence locally.
pub fn sync_zotero_document_state(ws: &mut AppWorkspaceView) {
    let pkg = ws.state.session.package();
    let prefs = read_zotero_document_prefs(pkg);
    let bibs = scan_zotero_bibliographies(pkg);
    let citations = scan_zotero_citations(pkg)
        .into_iter()
        .map(|c| rocx_contracts::ZoteroDocumentCitationInfo {
            story: format!("{:?}", c.story),
            part_path: c.part_id.as_str().to_owned(),
            paragraph_id: c.paragraph_id.0,
            begin_fld_char_id: c.begin_fld_char_id.0,
            cluster: c.cluster,
        })
        .collect();
    ws.dialog_host.zotero.document_prefs = prefs;
    ws.dialog_host.zotero.document_citations = citations;
    ws.dialog_host.zotero.has_bibliography = !bibs.is_empty();
}

/// Collects deduplicated offline item summaries embedded in the current document's citations.
#[must_use]
pub fn collect_document_cached_items(
    ws: &AppWorkspaceView,
    filter: &str,
) -> Vec<ZoteroItemSummary> {
    let needle = filter.trim().to_ascii_lowercase();
    let mut seen: BTreeMap<String, ZoteroItemSummary> = BTreeMap::new();
    for cit in scan_zotero_citations(ws.state.session.package()) {
        for item in cit.cluster.citation_items {
            let key = item
                .uris
                .first()
                .and_then(|u| ZoteroClient::<UreqZoteroTransport>::extract_item_key_from_uri(u))
                .or_else(|| {
                    item.item_data
                        .get("id")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned)
                })
                .unwrap_or_default();
            if key.is_empty() || seen.contains_key(&key) {
                continue;
            }
            let title = item
                .item_data
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let creators = format_csl_creators_display(&item.item_data);
            let year = extract_csl_year(&item.item_data);
            if !needle.is_empty()
                && !title.to_ascii_lowercase().contains(&needle)
                && !creators.to_ascii_lowercase().contains(&needle)
                && !year.contains(&needle)
            {
                continue;
            }
            let uri = item
                .uris
                .first()
                .cloned()
                .unwrap_or_else(|| format!("http://zotero.org/users/0/items/{key}"));
            seen.insert(
                key.clone(),
                ZoteroItemSummary {
                    key,
                    uri,
                    item_type: item
                        .item_data
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("document")
                        .to_owned(),
                    title,
                    creators_display: creators,
                    year,
                    container_title: item
                        .item_data
                        .get("container-title")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    doi: item
                        .item_data
                        .get("DOI")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    csl_json: item.item_data,
                    from_document_cache: true,
                },
            );
        }
    }
    seen.into_values().collect()
}

/// Probes the configured Zotero backend asynchronously without blocking the UI thread.
pub fn trigger_zotero_connection_probe(
    ws: &mut AppWorkspaceView,
    override_cfg: Option<ZoteroConfig>,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cfg = override_cfg.unwrap_or_else(|| ws.state.session.zotero_config().clone());
    let api_key = ws.state.session.zotero_api_key().cloned();
    let blocked = ws.state.session.policy().block_external_network;
    ws.dialog_host.zotero.probe_gen = ws.dialog_host.zotero.probe_gen.wrapping_add(1);
    let generation = ws.dialog_host.zotero.probe_gen;
    ws.dialog_host.zotero.probing = true;
    cx.notify();

    cx.spawn(async move |weak, cx| {
        let status = cx
            .background_executor()
            .spawn(async move {
                if !cfg.enabled {
                    ZoteroConnectionStatus {
                        state: ZoteroConnectionState::ZoteroNotRunning,
                        message: Some("Zotero integration is disabled in Settings.".to_owned()),
                        ..ZoteroConnectionStatus::default()
                    }
                } else {
                    ZoteroClient::new(cfg, api_key, blocked, UreqZoteroTransport::new())
                        .probe_status()
                }
            })
            .await;
        let _ = weak.update(cx, |view, cx| {
            if view.dialog_host.zotero.probe_gen == generation {
                view.dialog_host.zotero.connection_status = Some(status);
                view.dialog_host.zotero.probing = false;
                cx.notify();
            }
        });
    })
    .detach();
}

/// Searches the configured Zotero backend asynchronously, always merging offline document cache items.
pub fn trigger_zotero_search(
    ws: &mut AppWorkspaceView,
    query: String,
    collection_key: Option<String>,
    group_id: Option<String>,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cfg = ws.state.session.zotero_config().clone();
    let api_key = ws.state.session.zotero_api_key().cloned();
    let blocked = ws.state.session.policy().block_external_network;
    let cached = collect_document_cached_items(ws, &query);
    ws.dialog_host.zotero.search_gen = ws.dialog_host.zotero.search_gen.wrapping_add(1);
    let generation = ws.dialog_host.zotero.search_gen;
    ws.dialog_host.zotero.search_query = query.clone();
    ws.dialog_host.zotero.search_results = cached.clone();
    ws.dialog_host.zotero.searching = cfg.enabled;
    cx.notify();

    if !cfg.enabled {
        return;
    }

    cx.spawn(async move |weak, cx| {
        let fetched = cx
            .background_executor()
            .spawn(async move {
                let library = group_id
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map_or(ZoteroLibraryScope::MyLibrary, |id| {
                        ZoteroLibraryScope::Group(id.to_owned())
                    });
                let req = ZoteroSearchQuery {
                    query,
                    collection_key,
                    library,
                    limit: 50,
                    ..ZoteroSearchQuery::default()
                };
                ZoteroClient::new(cfg, api_key, blocked, UreqZoteroTransport::new())
                    .search_items(&req)
            })
            .await;
        let _ = weak.update(cx, |view, cx| {
            if view.dialog_host.zotero.search_gen != generation {
                return;
            }
            view.dialog_host.zotero.searching = false;
            let mut merged = fetched.unwrap_or_default();
            for item in cached {
                if !merged
                    .iter()
                    .any(|m| m.uri == item.uri || m.key == item.key)
                {
                    merged.push(item);
                }
            }
            view.dialog_host.zotero.search_results = merged;
            cx.notify();
        });
    })
    .detach();
}

/// Loads collections and groups asynchronously for the Zotero Library side pane.
pub fn trigger_zotero_collections_and_groups_load(
    ws: &mut AppWorkspaceView,
    group_id: Option<String>,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cfg = ws.state.session.zotero_config().clone();
    if !cfg.enabled {
        ws.dialog_host.zotero.collections.clear();
        ws.dialog_host.zotero.groups.clear();
        cx.notify();
        return;
    }
    let api_key = ws.state.session.zotero_api_key().cloned();
    let blocked = ws.state.session.policy().block_external_network;
    ws.dialog_host.zotero.browse_gen = ws.dialog_host.zotero.browse_gen.wrapping_add(1);
    let generation = ws.dialog_host.zotero.browse_gen;
    ws.dialog_host.zotero.browsing = true;
    cx.notify();

    cx.spawn(async move |weak, cx| {
        let (collections, groups) = cx
            .background_executor()
            .spawn(async move {
                let client = ZoteroClient::new(cfg, api_key, blocked, UreqZoteroTransport::new());
                let cols = client
                    .list_collections(group_id.as_deref())
                    .unwrap_or_default();
                let grps = client.list_groups().unwrap_or_default();
                (cols, grps)
            })
            .await;
        let _ = weak.update(cx, |view, cx| {
            if view.dialog_host.zotero.browse_gen == generation {
                view.dialog_host.zotero.browsing = false;
                view.dialog_host.zotero.collections = collections;
                view.dialog_host.zotero.groups = groups;
                cx.notify();
            }
        });
    })
    .detach();
}

/// Fetches updated metadata & reformats citations off the UI thread, committing via `zotero.applyRefresh`.
pub fn trigger_zotero_document_refresh(
    ws: &mut AppWorkspaceView,
    offline_only: bool,
    cx: &mut Context<AppWorkspaceView>,
) {
    let pkg = ws.state.session.package();
    let scanned = scan_zotero_citations(pkg);
    let bibs = scan_zotero_bibliographies(pkg);
    if scanned.is_empty() && bibs.is_empty() {
        return;
    }
    let cfg = ws.state.session.zotero_config().clone();
    let prefs = read_zotero_document_prefs(pkg).unwrap_or_else(|| ZoteroDocumentPrefs {
        style_id: cfg.default_style_id.clone(),
        locale: cfg.default_locale.clone(),
        ..ZoteroDocumentPrefs::default()
    });
    ws.dialog_host.zotero.refresh_gen = ws.dialog_host.zotero.refresh_gen.wrapping_add(1);
    let generation = ws.dialog_host.zotero.refresh_gen;
    ws.dialog_host.zotero.refreshing = true;
    let doc_id = ws.state.session.document_id().as_str().to_owned();
    let snap = RefreshSnapshot {
        doc_id,
        generation,
        config: cfg,
        api_key: ws.state.session.zotero_api_key().cloned(),
        block_external_network: ws.state.session.policy().block_external_network,
        profile_dir: ws.state.session.zotero_profile_dir().map(PathBuf::from),
        prefs,
        citations: scanned
            .into_iter()
            .map(|c| (c.begin_fld_char_id.0, c.cluster))
            .collect(),
        bib_options: bibs.first().map(|b| b.options.clone()),
        offline_only,
    };
    cx.notify();

    cx.spawn(async move |weak, cx| {
        let result = cx
            .background_executor()
            .spawn(async move { run_refresh_worker(snap) })
            .await;
        let _ = weak.update(cx, |view, cx| {
            view.dialog_host.zotero.refreshing = false;
            match result {
                Ok(commit) => {
                    let active_doc_id = view.state.session.document_id().as_str();
                    if !is_refresh_result_current(
                        &commit.doc_id,
                        active_doc_id,
                        commit.generation,
                        view.dialog_host.zotero.refresh_gen,
                    ) {
                        return;
                    }
                    if let Ok(cmd) = CommandId::new("zotero.applyRefresh") {
                        let _ = view
                            .state
                            .session
                            .execute_command(CommandRequest::new(cmd, commit.payload));
                        sync_zotero_document_state(view);
                        view.invalidate_word_count_caches();
                    }
                }
                Err(msg) => {
                    view.dialog_host.zotero.error_message = Some(msg);
                }
            }
            cx.notify();
        });
    })
    .detach();
}

#[cfg(test)]
mod tests;
