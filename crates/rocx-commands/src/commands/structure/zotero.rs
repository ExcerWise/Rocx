//! Direct Zotero Reference Manager command handlers and chrome slot integration.

use std::collections::BTreeMap;

use rocx_contracts::{
    NodeId, ZoteroBibOptions, ZoteroCitationCluster, ZoteroCitationItem,
    ZoteroDocumentCitationInfo, ZoteroDocumentPrefs, ZoteroItemSummary, ZoteroNoteType,
    ZoteroStyledParagraph, ZoteroStyledRun,
};
use rocx_store::{
    LifecycleOp, NodeKind, NoteKind, OoxmlNode, StoryScope, TransactionOptions, TreeDocOp,
    find_zotero_citation_at_cursor, format_zotero_bibl_instruction,
    format_zotero_citation_instruction, read_zotero_document_prefs, scan_zotero_bibliographies,
    scan_zotero_citations,
};
use rocx_zotero::{
    CslStyleRegistry, UreqZoteroTransport, ZoteroClient, ZoteroLibraryScope, ZoteroSearchQuery,
    csl_json_to_bib_source, extract_csl_year, format_csl_creators_display,
    format_document_citations,
};
use serde_json::{Value, json};

use super::super::{
    RegisteredCommand, ensure_selection_editable, obj_or_empty, opt_bool, opt_node_id, opt_str,
    opt_usize, register_cmd, reject_unknown_keys, story_part, u32_to_usize,
};
use super::{
    CaretPosition, DocumentSelection, can_always_hf_state, can_body_only_toc,
    can_edit_bib_lifecycle, can_edit_sel, story_scope_list_for_update_all_export,
};
use crate::error::CommandError;
use crate::policy::AuditEventKind;
use crate::session::EditorSession;

pub(super) fn register_zotero_commands(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    for (id, exec) in [
        ("zotero.status", exec_zotero_status as _),
        ("zotero.configure", exec_zotero_configure as _),
        ("zotero.search", exec_zotero_search as _),
        ("zotero.listCollections", exec_zotero_list_collections as _),
        ("zotero.listGroups", exec_zotero_list_groups as _),
        ("zotero.listStyles", exec_zotero_list_styles as _),
        (
            "zotero.listDocumentCitations",
            exec_zotero_list_document_citations as _,
        ),
        (
            "zotero.getDocumentPrefs",
            exec_zotero_get_document_prefs as _,
        ),
    ] {
        register_cmd(entries, id, false, false, can_always_hf_state, exec);
    }

    register_cmd(
        entries,
        "zotero.setDocumentPrefs",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_zotero_set_document_prefs,
    );
    register_cmd(
        entries,
        "zotero.insertCitation",
        true,
        true,
        can_edit_sel,
        exec_zotero_insert_citation,
    );
    register_cmd(
        entries,
        "zotero.editCitation",
        true,
        true,
        can_edit_sel,
        exec_zotero_edit_citation,
    );
    register_cmd(
        entries,
        "zotero.insertBibliography",
        true,
        true,
        can_body_only_toc,
        exec_zotero_insert_bibliography,
    );
    register_cmd(
        entries,
        "zotero.refresh",
        true,
        true,
        can_edit_sel,
        exec_zotero_refresh,
    );
    register_cmd(
        entries,
        "zotero.applyRefresh",
        true,
        true,
        can_edit_sel,
        exec_zotero_apply_refresh,
    );
    register_cmd(
        entries,
        "zotero.unlinkCitations",
        true,
        true,
        can_edit_sel,
        exec_zotero_unlink_citations,
    );
    register_cmd(
        entries,
        "zotero.importToOoxmlSources",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_zotero_import_to_ooxml_sources,
    );
}

fn build_client(session: &EditorSession) -> ZoteroClient<UreqZoteroTransport> {
    ZoteroClient::new(
        session.zotero_config().clone(),
        session.zotero_api_key().cloned(),
        session.policy().block_external_network,
        UreqZoteroTransport::new(),
    )
}

fn build_style_registry(session: &EditorSession) -> CslStyleRegistry {
    CslStyleRegistry::from_config(session.zotero_config(), session.zotero_profile_dir())
}

fn emit_zotero_audit(session: &EditorSession, detail: &str) {
    if session.policy().require_audit_logging {
        session.emit_audit_event(AuditEventKind::Custom(detail.to_owned()), detail);
    }
}

fn parse_zotero_uri_scope_and_key(uri: &str) -> Option<(ZoteroLibraryScope, String)> {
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

fn random_citation_id() -> String {
    let mut buf = [0u8; 6];
    let _ = getrandom::fill(&mut buf);

    let mut out = String::with_capacity(8);

    for b in buf {
        let idx = (b % 36) as usize;
        let ch = if idx < 10 {
            char::from(b'0' + idx as u8)
        } else {
            char::from(b'a' + (idx - 10) as u8)
        };
        out.push(ch);
    }

    out
}

fn ensure_effective_prefs(session: &EditorSession) -> ZoteroDocumentPrefs {
    if let Some(prefs) = read_zotero_document_prefs(session.package()) {
        return prefs;
    }

    let cfg = session.zotero_config();

    ZoteroDocumentPrefs {
        session_id: random_citation_id(),
        style_id: cfg.default_style_id.clone(),
        locale: cfg.default_locale.clone(),
        ..ZoteroDocumentPrefs::default()
    }
}

fn map_zotero_err(err: rocx_zotero::ZoteroError) -> CommandError {
    match err {
        rocx_zotero::ZoteroError::BlockedByPolicy(msg) => {
            CommandError::BadRequest(format!("blocked by policy: {msg}"))
        }
        rocx_zotero::ZoteroError::InvalidConfig(msg)
        | rocx_zotero::ZoteroError::Parse(msg)
        | rocx_zotero::ZoteroError::CslStyle(msg) => CommandError::BadRequest(msg),
        other => CommandError::InternalError(other.to_string()),
    }
}

fn story_label(story: &StoryScope) -> &'static str {
    match story {
        StoryScope::Body => "body",
        StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        } => "footnote",
        StoryScope::NotesPart {
            note_kind: NoteKind::Endnote,
        } => "endnote",
        StoryScope::HeaderFooter { .. } => "headerFooter",
        StoryScope::Comments => "comments",
    }
}

fn collect_document_cached_items(session: &EditorSession) -> Vec<ZoteroItemSummary> {
    let mut seen = BTreeMap::new();

    for cit in scan_zotero_citations(session.package()) {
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

            let uri = item
                .uris
                .first()
                .cloned()
                .unwrap_or_else(|| format!("http://zotero.org/users/0/items/{key}"));
            let title = item
                .item_data
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let item_type = item
                .item_data
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("document")
                .to_owned();
            let container_title = item
                .item_data
                .get("container-title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let doi = item
                .item_data
                .get("DOI")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);

            seen.insert(
                key.clone(),
                ZoteroItemSummary {
                    key,
                    uri,
                    item_type,
                    title,
                    creators_display: format_csl_creators_display(&item.item_data),
                    year: extract_csl_year(&item.item_data),
                    container_title,
                    doi,
                    csl_json: item.item_data,
                    from_document_cache: true,
                },
            );
        }
    }

    seen.into_values().collect()
}

fn exec_zotero_status(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let status = if session.policy().block_external_network
        && matches!(
            session.zotero_config().mode,
            rocx_contracts::ZoteroConnectionMode::WebApi
        ) {
        rocx_contracts::ZoteroConnectionStatus {
            state: rocx_contracts::ZoteroConnectionState::BlockedByPolicy,
            message: Some("External network access is blocked by policy.".to_owned()),
            ..rocx_contracts::ZoteroConnectionStatus::default()
        }
    } else if !session.zotero_config().enabled {
        rocx_contracts::ZoteroConnectionStatus {
            state: rocx_contracts::ZoteroConnectionState::ZoteroNotRunning,
            message: Some("Zotero integration is disabled in Settings.".to_owned()),
            ..rocx_contracts::ZoteroConnectionStatus::default()
        }
    } else {
        build_client(session).probe_status()
    };

    Ok((
        false,
        serde_json::to_value(status).map_err(|e| CommandError::InternalError(e.to_string()))?,
    ))
}

fn apply_zotero_cfg_fields(
    cfg: &mut rocx_contracts::ZoteroConfig,
    map: &serde_json::Map<String, Value>,
) -> Result<(), CommandError> {
    if let Some(enabled) = opt_bool(map, "enabled")? {
        cfg.enabled = enabled;
    }

    if let Some(mode_raw) = opt_str(map, "mode")? {
        cfg.mode = match mode_raw.trim() {
            "local" | "Local" => rocx_contracts::ZoteroConnectionMode::Local,
            "webApi" | "web" | "WebApi" => rocx_contracts::ZoteroConnectionMode::WebApi,
            "auto" | "Auto" => rocx_contracts::ZoteroConnectionMode::Auto,
            other => {
                return Err(CommandError::BadRequest(format!(
                    "unsupported Zotero connection mode `{other}`"
                )));
            }
        };
    }

    if let Some(ep) = opt_str(map, "localEndpoint")? {
        cfg.local_endpoint = ep.trim().to_owned();
    }

    if let Some(allow_remote) = opt_bool(map, "allowRemoteLocal")? {
        cfg.allow_remote_local = allow_remote;
    }

    if let Some(uid) = opt_str(map, "webUserId")? {
        cfg.web_user_id = uid.trim().to_owned();
    }

    if let Some(style_id) = opt_str(map, "defaultStyleId")? {
        cfg.default_style_id = style_id.trim().to_owned();
    }

    if let Some(locale) = opt_str(map, "defaultLocale")? {
        cfg.default_locale = locale.trim().to_owned();
    }

    if let Some(ms) = map.get("timeoutMs").and_then(Value::as_u64) {
        cfg.timeout_ms = u32::try_from(ms)
            .map_err(|_| CommandError::BadRequest("invalid `timeoutMs`".to_owned()))?;
    }

    if let Some(auto) = opt_bool(map, "autoRefreshOnInsert")? {
        cfg.auto_refresh_on_insert = auto;
    }

    Ok(())
}

fn exec_zotero_configure(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "enabled",
            "mode",
            "localEndpoint",
            "allowRemoteLocal",
            "webUserId",
            "apiKey",
            "clearApiKey",
            "defaultStyleId",
            "defaultLocale",
            "timeoutMs",
            "autoRefreshOnInsert",
        ],
    )?;
    let mut cfg = session.zotero_config().clone();
    apply_zotero_cfg_fields(&mut cfg, map)?;
    cfg.validate()
        .map_err(|e| CommandError::BadRequest(e.to_string()))?;

    if opt_bool(map, "clearApiKey")?.unwrap_or(false) {
        session.set_zotero_api_key(None);
    } else if let Some(raw_key) = opt_str(map, "apiKey")? {
        let trimmed = raw_key.trim();

        if trimmed.is_empty() {
            session.set_zotero_api_key(None);
        } else {
            session.set_zotero_api_key(Some(rocx_contracts::SecretCredential::new(trimmed)));
        }
    }

    let enabled = cfg.enabled;
    let mode = cfg.mode;
    session.set_zotero_config(cfg);

    // Never echo secrets back in the response payload.
    Ok((
        false,
        json!({
            "enabled": enabled,
            "mode": mode,
            "hasApiKey": session.zotero_api_key().is_some(),
        }),
    ))
}

fn exec_zotero_search(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "query",
            "everything",
            "collectionKey",
            "groupId",
            "start",
            "limit",
            "includeDocumentCache",
        ],
    )?;
    let query_text = opt_str(map, "query")?.unwrap_or("").to_owned();
    let include_cache = opt_bool(map, "includeDocumentCache")?.unwrap_or(true);
    let library = opt_str(map, "groupId")?
        .filter(|s| !s.trim().is_empty())
        .map_or(ZoteroLibraryScope::MyLibrary, |g| {
            ZoteroLibraryScope::Group(g.to_owned())
        });
    let req = ZoteroSearchQuery {
        query: query_text.clone(),
        everything: opt_bool(map, "everything")?.unwrap_or(false),
        collection_key: opt_str(map, "collectionKey")?.map(ToOwned::to_owned),
        library,
        start: opt_usize(map, "start")?.unwrap_or(0),
        limit: opt_usize(map, "limit")?.unwrap_or(25).clamp(1, 100),
    };

    let mut items = if !session.zotero_config().enabled {
        if include_cache {
            Vec::new()
        } else {
            return Err(CommandError::BadRequest(
                "Zotero integration is disabled in Settings.".to_owned(),
            ));
        }
    } else {
        match build_client(session).search_items(&req) {
            Ok(list) => list,
            Err(err) if include_cache => {
                let _ = err;
                Vec::new()
            }
            Err(err) => return Err(map_zotero_err(err)),
        }
    };

    if include_cache {
        let needle = query_text.trim().to_ascii_lowercase();

        for cached in collect_document_cached_items(session) {
            if !needle.is_empty()
                && !cached.title.to_ascii_lowercase().contains(&needle)
                && !cached
                    .creators_display
                    .to_ascii_lowercase()
                    .contains(&needle)
                && !cached.year.contains(&needle)
            {
                continue;
            }

            if !items
                .iter()
                .any(|i| i.uri == cached.uri || i.key == cached.key)
            {
                items.push(cached);
            }
        }
    }

    Ok((false, json!({ "items": items })))
}

fn exec_zotero_list_collections(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["groupId"])?;
    if !session.zotero_config().enabled {
        return Ok((false, json!({ "collections": [] })));
    }
    let collections = build_client(session)
        .list_collections(opt_str(map, "groupId")?)
        .map_err(map_zotero_err)?;

    Ok((false, json!({ "collections": collections })))
}

fn exec_zotero_list_groups(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    if !session.zotero_config().enabled {
        return Ok((false, json!({ "groups": [] })));
    }
    let groups = build_client(session)
        .list_groups()
        .map_err(map_zotero_err)?;

    Ok((false, json!({ "groups": groups })))
}

fn exec_zotero_list_styles(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let styles = build_style_registry(session).list_available_styles();

    Ok((false, json!({ "styles": styles })))
}

fn exec_zotero_list_document_citations(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let pkg = session.package();
    let prefs = read_zotero_document_prefs(pkg);
    let citations: Vec<ZoteroDocumentCitationInfo> = scan_zotero_citations(pkg)
        .into_iter()
        .map(|c| ZoteroDocumentCitationInfo {
            story: story_label(&c.story).to_owned(),
            part_path: c.part_id.as_str().to_owned(),
            paragraph_id: c.paragraph_id.0,
            begin_fld_char_id: c.begin_fld_char_id.0,
            cluster: c.cluster,
        })
        .collect();
    let bibs = scan_zotero_bibliographies(pkg);
    let ordered = session.ordered_selection();
    let active_story = session.selection().story();
    let cursor_citation_id = match active_story {
        StoryScope::Body => find_zotero_citation_at_cursor(
            pkg.main_part(),
            session.store().body().index(),
            ordered.start.paragraph_id,
            u32_to_usize(ordered.start.utf16_offset),
        )
        .map(|(bid, _)| bid.0),
        other => story_part(pkg, other).and_then(|part| {
            let idx = rocx_store::PartIndex::build(part);
            find_zotero_citation_at_cursor(
                part,
                &idx,
                ordered.start.paragraph_id,
                u32_to_usize(ordered.start.utf16_offset),
            )
            .map(|(bid, _)| bid.0)
        }),
    };

    Ok((
        false,
        json!({
            "prefs": prefs,
            "citations": citations,
            "citationCount": citations.len(),
            "hasBibliography": !bibs.is_empty(),
            "cursorCitationId": cursor_citation_id,
        }),
    ))
}

fn exec_zotero_get_document_prefs(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let prefs = read_zotero_document_prefs(session.package());

    Ok((false, json!({ "prefs": prefs })))
}

fn reformat_all_in_session(
    session: &mut EditorSession,
    prefs: &ZoteroDocumentPrefs,
    fresh_items: &BTreeMap<String, Value>,
) -> Result<usize, CommandError> {
    let scanned = scan_zotero_citations(session.package());
    let bibs = scan_zotero_bibliographies(session.package());

    if scanned.is_empty() && bibs.is_empty() {
        return Ok(0);
    }

    let mut clusters: Vec<ZoteroCitationCluster> =
        scanned
            .iter()
            .map(|s| {
                let mut cl = s.cluster.clone();

                for item in &mut cl.citation_items {
                    if let Some(key) = item.uris.first().and_then(|u| {
                        ZoteroClient::<UreqZoteroTransport>::extract_item_key_from_uri(u)
                    }) && let Some(updated) = fresh_items.get(&key)
                    {
                        item.item_data = updated.clone();
                    }
                }

                cl
            })
            .collect();
    let registry = build_style_registry(session);
    let style = registry.resolve_style(&prefs.style_id, &prefs.locale);
    let bib_opts = bibs.first().map(|b| &b.options);
    let output = format_document_citations(&clusters, bib_opts, &style, &prefs.locale)
        .map_err(map_zotero_err)?;

    let mut ops_by_story: BTreeMap<String, (StoryScope, Vec<TreeDocOp>)> = BTreeMap::new();

    for (idx, sc) in scanned.iter().enumerate() {
        let Some(runs) = output.cluster_runs.get(idx) else {
            continue;
        };
        let plain = output.cluster_plain.get(idx).cloned().unwrap_or_default();
        clusters[idx].plain_citation = plain.clone();
        clusters[idx].formatted_citation = plain;
        let instr = format_zotero_citation_instruction(&clusters[idx])?;
        let key = sc.part_id.as_str().to_owned();
        let entry = ops_by_story
            .entry(key)
            .or_insert_with(|| (sc.story.clone(), Vec::new()));
        entry.1.push(TreeDocOp::UpdateZoteroCitation {
            begin_fld_char_id: sc.begin_fld_char_id,
            instruction: Some(instr),
            runs: runs.clone(),
        });
    }

    let mut updated_count = scanned.len();

    for (_, (story, ops)) in ops_by_story {
        if !ops.is_empty() {
            session.transact_story(story, ops, TransactionOptions::interactive())?;
        }
    }

    if let Some(first_bib) = bibs.first() {
        let instr = format_zotero_bibl_instruction(&first_bib.options)?;
        session.transact_story(
            StoryScope::Body,
            [TreeDocOp::ReplaceZoteroBibliography {
                begin_fld_char_id: first_bib.begin_fld_char_id,
                instruction: Some(instr),
                paragraphs: output.bibliography,
            }],
            TransactionOptions::interactive(),
        )?;
        updated_count += 1;
    }

    Ok(updated_count)
}

fn exec_zotero_set_document_prefs(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "styleId",
            "locale",
            "noteType",
            "automaticJournalAbbreviations",
            "reformat",
        ],
    )?;
    let mut prefs = ensure_effective_prefs(session);

    if let Some(style_id) = opt_str(map, "styleId")? {
        prefs.style_id = style_id.trim().to_owned();
    }

    if let Some(locale) = opt_str(map, "locale")? {
        prefs.locale = locale.trim().to_owned();
    }

    if let Some(note_raw) = opt_str(map, "noteType")? {
        prefs.note_type = ZoteroNoteType::from_pref_value(note_raw);
    }

    if let Some(auto_abbr) = opt_bool(map, "automaticJournalAbbreviations")? {
        prefs.automatic_journal_abbreviations = auto_abbr;
    }

    session.apply_lifecycle_op(
        &LifecycleOp::SetZoteroDocumentPrefs(Some(prefs.clone())),
        TransactionOptions::interactive(),
    )?;

    let reformatted = if opt_bool(map, "reformat")?.unwrap_or(true) {
        reformat_all_in_session(session, &prefs, &BTreeMap::new())?
    } else {
        0
    };

    Ok((true, json!({ "prefs": prefs, "reformatted": reformatted })))
}

fn parse_cluster_items(val: Option<&Value>) -> Result<Vec<ZoteroCitationItem>, CommandError> {
    let Some(raw) = val else {
        return Err(CommandError::BadRequest(
            "missing required array `items`".to_owned(),
        ));
    };
    let items: Vec<ZoteroCitationItem> = serde_json::from_value(raw.clone())
        .map_err(|e| CommandError::BadRequest(format!("invalid `items` payload: {e}")))?;

    if items.is_empty() {
        return Err(CommandError::BadRequest(
            "citation cluster must contain at least one item".to_owned(),
        ));
    }

    Ok(items)
}

fn exec_zotero_insert_citation(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["paragraphId", "offset", "items", "unsorted"])?;
    ensure_selection_editable(session)?;

    let items = parse_cluster_items(map.get("items"))?;
    let prefs = ensure_effective_prefs(session);
    let has_prefs = read_zotero_document_prefs(session.package()).is_some();

    if !has_prefs {
        session.apply_lifecycle_op(
            &LifecycleOp::SetZoteroDocumentPrefs(Some(prefs.clone())),
            TransactionOptions::interactive(),
        )?;
    }

    let registry = build_style_registry(session);
    let style = registry.resolve_style(&prefs.style_id, &prefs.locale);
    let mut story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let explicit_pos = map.get("paragraphId").is_some() || map.get("offset").is_some();
    let mut paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let mut offset =
        opt_usize(map, "offset")?.unwrap_or_else(|| u32_to_usize(ordered.start.utf16_offset));
    let mut note_index = 0u32;
    let mut inserted_in_note = false;

    if style.is_note_style() && matches!(story, StoryScope::Body) {
        let note_kind = match prefs.note_type {
            ZoteroNoteType::Footnotes => NoteKind::Footnote,
            ZoteroNoteType::Endnotes => NoteKind::Endnote,
        };
        let summary = session.apply_lifecycle_op(
            &LifecycleOp::InsertNote {
                note_kind,
                paragraph_id,
                offset,
                text: " ".to_owned(),
            },
            TransactionOptions::interactive(),
        )?;
        let existing_note_citations = scan_zotero_citations(session.package())
            .into_iter()
            .filter(|c| c.cluster.note_index > 0)
            .count();
        note_index = u32::try_from(existing_note_citations + 1).unwrap_or(u32::MAX);

        if let Some(note_elem_id) = summary.created_nodes.first().copied()
            && let Some(notes_part) =
                story_part(session.package(), &StoryScope::NotesPart { note_kind })
            && let Some(note_el) = notes_part
                .root
                .children
                .iter()
                .find_map(|child| match child {
                    OoxmlNode::Element(el) if el.id == note_elem_id => Some(el),
                    _ => None,
                })
            && let Some(note_para) = note_el.children.iter().find_map(|child| match child {
                OoxmlNode::Element(p) if p.kind == NodeKind::Paragraph => Some(p),
                _ => None,
            })
        {
            story = StoryScope::NotesPart { note_kind };
            paragraph_id = note_para.id;
            offset = 1;
            inserted_in_note = true;
        }
    }

    let mut cluster = ZoteroCitationCluster {
        citation_id: random_citation_id(),
        note_index,
        unsorted: opt_bool(map, "unsorted")?.unwrap_or(false),
        citation_items: items,
        ..ZoteroCitationCluster::default()
    };
    let output =
        format_document_citations(std::slice::from_ref(&cluster), None, &style, &prefs.locale)
            .map_err(map_zotero_err)?;
    let runs = output
        .cluster_runs
        .into_iter()
        .next()
        .unwrap_or_else(|| vec![ZoteroStyledRun::plain("[?]")]);
    let inserted_utf16_len: usize = runs.iter().map(|r| r.text.encode_utf16().count()).sum();
    let plain = output.cluster_plain.into_iter().next().unwrap_or_default();
    cluster.plain_citation = plain.clone();
    cluster.formatted_citation = plain.clone();
    let instr = format_zotero_citation_instruction(&cluster)?;

    session.transact_story(
        story.clone(),
        [TreeDocOp::InsertZoteroCitation {
            paragraph_id,
            offset,
            instruction: instr,
            runs,
        }],
        TransactionOptions::interactive(),
    )?;

    if !inserted_in_note && !explicit_pos {
        let part_id = session.selection().part_id().clone();
        let next_offset =
            u32::try_from(offset.saturating_add(inserted_utf16_len)).unwrap_or(u32::MAX);
        let _ = session.set_selection(DocumentSelection::collapsed(
            story,
            CaretPosition {
                part_id,
                paragraph_id,
                utf16_offset: next_offset,
            },
        ));
    }

    if session.zotero_config().auto_refresh_on_insert {
        let _ = reformat_all_in_session(session, &prefs, &BTreeMap::new());
    }

    Ok((
        true,
        json!({ "citationId": cluster.citation_id, "formatted": plain }),
    ))
}

fn exec_zotero_edit_citation(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["beginFldCharId", "items", "unsorted"])?;
    ensure_selection_editable(session)?;
    let begin_id = opt_node_id(map, "beginFldCharId")?
        .ok_or_else(|| CommandError::BadRequest("missing `beginFldCharId`".to_owned()))?;
    let items = parse_cluster_items(map.get("items"))?;
    let target = scan_zotero_citations(session.package())
        .into_iter()
        .find(|c| c.begin_fld_char_id == begin_id)
        .ok_or_else(|| CommandError::BadRequest("Zotero citation field not found".to_owned()))?;
    let mut cluster = target.cluster;
    cluster.citation_items = items;

    if let Some(unsorted) = opt_bool(map, "unsorted")? {
        cluster.unsorted = unsorted;
    }

    let prefs = ensure_effective_prefs(session);
    let registry = build_style_registry(session);
    let style = registry.resolve_style(&prefs.style_id, &prefs.locale);
    let output =
        format_document_citations(std::slice::from_ref(&cluster), None, &style, &prefs.locale)
            .map_err(map_zotero_err)?;
    let runs = output.cluster_runs.into_iter().next().unwrap_or_default();
    let plain = output.cluster_plain.into_iter().next().unwrap_or_default();
    cluster.plain_citation = plain.clone();
    cluster.formatted_citation = plain.clone();
    let instr = format_zotero_citation_instruction(&cluster)?;

    session.transact_story(
        target.story,
        [TreeDocOp::UpdateZoteroCitation {
            begin_fld_char_id: begin_id,
            instruction: Some(instr),
            runs,
        }],
        TransactionOptions::interactive(),
    )?;

    if session.zotero_config().auto_refresh_on_insert {
        let _ = reformat_all_in_session(session, &prefs, &BTreeMap::new());
    }

    Ok((
        true,
        json!({ "citationId": cluster.citation_id, "formatted": plain }),
    ))
}

fn exec_zotero_insert_bibliography(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["insertAfterParagraphId"])?;
    ensure_selection_editable(session)?;

    let mut prefs = ensure_effective_prefs(session);
    prefs.has_bibliography = true;
    session.apply_lifecycle_op(
        &LifecycleOp::SetZoteroDocumentPrefs(Some(prefs.clone())),
        TransactionOptions::interactive(),
    )?;

    let scanned = scan_zotero_citations(session.package());
    let clusters: Vec<_> = scanned.into_iter().map(|s| s.cluster).collect();
    let existing_bibs = scan_zotero_bibliographies(session.package());
    let opts = existing_bibs
        .first()
        .map_or_else(ZoteroBibOptions::default, |b| b.options.clone());
    let registry = build_style_registry(session);
    let style = registry.resolve_style(&prefs.style_id, &prefs.locale);
    let output = format_document_citations(&clusters, Some(&opts), &style, &prefs.locale)
        .map_err(map_zotero_err)?;
    let instr = format_zotero_bibl_instruction(&opts)?;
    let entry_count = output.bibliography.len();

    if let Some(first_bib) = existing_bibs.first() {
        session.transact_story(
            StoryScope::Body,
            [TreeDocOp::ReplaceZoteroBibliography {
                begin_fld_char_id: first_bib.begin_fld_char_id,
                instruction: Some(instr),
                paragraphs: output.bibliography,
            }],
            TransactionOptions::interactive(),
        )?;
    } else {
        let insert_after_paragraph_id = opt_node_id(map, "insertAfterParagraphId")?
            .or_else(|| Some(session.ordered_selection().start.paragraph_id));
        session.transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertZoteroBibliography {
                insert_after_paragraph_id,
                instruction: instr,
                paragraphs: output.bibliography,
            }],
            TransactionOptions::interactive(),
        )?;
    }

    Ok((true, json!({ "entryCount": entry_count })))
}

fn exec_zotero_refresh(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["offlineOnly"])?;
    ensure_selection_editable(session)?;

    let prefs = ensure_effective_prefs(session);
    let mut fresh_items = BTreeMap::new();

    if session.zotero_config().enabled && !opt_bool(map, "offlineOnly")?.unwrap_or(false) {
        let mut keys_by_scope: BTreeMap<Option<String>, Vec<String>> = BTreeMap::new();

        for cit in scan_zotero_citations(session.package()) {
            for item in cit.cluster.citation_items {
                let Some(uri) = item.uris.first() else {
                    continue;
                };

                if let Some((scope, key)) = parse_zotero_uri_scope_and_key(uri) {
                    let group_id = match scope {
                        ZoteroLibraryScope::MyLibrary => None,
                        ZoteroLibraryScope::Group(gid) => Some(gid),
                    };
                    let bucket = keys_by_scope.entry(group_id).or_default();

                    if !bucket.contains(&key) {
                        bucket.push(key);
                    }
                }
            }
        }

        let client = build_client(session);

        for (group_id, keys) in keys_by_scope {
            let scope = group_id.map_or(ZoteroLibraryScope::MyLibrary, ZoteroLibraryScope::Group);

            if let Ok(fetched) = client.fetch_items_by_keys(&scope, &keys) {
                fresh_items.extend(fetched);
            }
        }
    }

    let updated = reformat_all_in_session(session, &prefs, &fresh_items)?;
    emit_zotero_audit(session, "zotero.sync");

    Ok((updated > 0, json!({ "updatedCount": updated })))
}

fn exec_zotero_apply_refresh(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["citations", "bibliography"])?;
    ensure_selection_editable(session)?;
    let mut updated = 0usize;

    if let Some(arr) = map.get("citations").and_then(Value::as_array) {
        let scanned = scan_zotero_citations(session.package());
        let mut ops_by_story: BTreeMap<String, (StoryScope, Vec<TreeDocOp>)> = BTreeMap::new();

        for entry in arr {
            let Some(bid) = entry.get("beginFldCharId").and_then(Value::as_u64) else {
                continue;
            };
            let Some(sc) = scanned.iter().find(|s| s.begin_fld_char_id.0 == bid) else {
                continue;
            };
            let runs: Vec<ZoteroStyledRun> = entry
                .get("runs")
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            let instruction = entry
                .get("instruction")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let key = sc.part_id.as_str().to_owned();
            ops_by_story
                .entry(key)
                .or_insert_with(|| (sc.story.clone(), Vec::new()))
                .1
                .push(TreeDocOp::UpdateZoteroCitation {
                    begin_fld_char_id: NodeId(bid),
                    instruction,
                    runs,
                });
            updated += 1;
        }

        for (_, (story, ops)) in ops_by_story {
            if !ops.is_empty() {
                session.transact_story(story, ops, TransactionOptions::interactive())?;
            }
        }
    }

    if let Some(bib_val) = map.get("bibliography")
        && let Some(first_bib) = scan_zotero_bibliographies(session.package())
            .into_iter()
            .next()
    {
        let paragraphs: Vec<ZoteroStyledParagraph> = serde_json::from_value(bib_val.clone())
            .map_err(|e| CommandError::BadRequest(format!("invalid bibliography payload: {e}")))?;
        session.transact_story(
            StoryScope::Body,
            [TreeDocOp::ReplaceZoteroBibliography {
                begin_fld_char_id: first_bib.begin_fld_char_id,
                instruction: None,
                paragraphs,
            }],
            TransactionOptions::interactive(),
        )?;
        updated += 1;
    }

    emit_zotero_audit(session, "zotero.sync");

    Ok((updated > 0, json!({ "updatedCount": updated })))
}

fn exec_zotero_unlink_citations(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    ensure_selection_editable(session)?;

    let scopes = story_scope_list_for_update_all_export(session.package());
    let mut touched = false;

    for story in scopes {
        let change = session.transact_story(
            story,
            [TreeDocOp::UnlinkZoteroFields],
            TransactionOptions::interactive(),
        )?;

        if !change.touched_parts.is_empty() {
            touched = true;
        }
    }

    if read_zotero_document_prefs(session.package()).is_some() {
        session.apply_lifecycle_op(
            &LifecycleOp::SetZoteroDocumentPrefs(None),
            TransactionOptions::interactive(),
        )?;
        touched = true;
    }

    emit_zotero_audit(session, "zotero.unlink");

    Ok((touched, json!({ "unlinked": touched })))
}

fn exec_zotero_import_to_ooxml_sources(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["items"])?;
    let raw_items = map
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| CommandError::BadRequest("missing `items` array".to_owned()))?;
    let mut imported_tags = Vec::new();

    for (idx, val) in raw_items.iter().enumerate() {
        let fallback = format!("Zotero{}", idx + 1);
        let source = csl_json_to_bib_source(val, &fallback).map_err(map_zotero_err)?;
        let tag = source.tag.clone();
        session.apply_lifecycle_op(
            &LifecycleOp::UpsertBibSource { source },
            TransactionOptions::interactive(),
        )?;
        imported_tags.push(tag);
    }

    Ok((
        !imported_tags.is_empty(),
        json!({ "importedTags": imported_tags }),
    ))
}
