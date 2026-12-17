use rocx_commands::{
    CommandRequest, EditorSession, FindOptions, PathSandbox, RIBBON_TABS, SessionConfig,
    execute_slot, find_all,
};
use rocx_contracts::CommandId;
use rocx_i18n::{Locale, catalog};
use rocx_store::{
    OoxmlProperty, PackageKind, StyleDefinition, StyleKind, StyleOp, TemplateUpdateOutcome,
    TransactionOptions, embedded_default_normal_dotx, get_style, new_document_from_template,
};
use serde_json::json;

use crate::chrome_router::{ChromeActivationResult, NoopChromeCallbacks};
use crate::profile::{DesktopSettings, ProfilePaths};
use crate::state::{DesktopChromeState, DocumentWindowState};

use super::{
    QuickFindRequest, apply_clear_direct_formatting, apply_style_gallery_chip,
    build_style_inspector_summary, collect_navigation_outline, compute_quick_find_matches,
    filter_recent_files_for_sandbox, jump_caret_to_heading, jump_selection_to_find_match,
    load_backstage_personal_templates, visible_ribbon_tabs,
};

fn test_session_with_doc() -> EditorSession {
    let tpl = embedded_default_normal_dotx();
    let pkg = new_document_from_template(&tpl, None, false).expect("new doc from default template");
    assert_eq!(pkg.package_kind(), PackageKind::Document);
    EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session")
}

fn test_window_state(session: EditorSession, root: std::path::PathBuf) -> DocumentWindowState {
    DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(root),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    )
}

fn exec(session: &mut EditorSession, cmd: &str, params: serde_json::Value) {
    session
        .execute_command(CommandRequest::new(CommandId::new(cmd).unwrap(), params))
        .expect(cmd);
}

fn ensure_heading_style(session: &mut EditorSession, level: u8) {
    let style_id = format!("Heading{level}");
    if get_style(session.package(), &style_id).is_some() {
        return;
    }
    let mut def = StyleDefinition::new(StyleKind::Paragraph, style_id, format!("Heading {level}"));
    def.based_on = Some("Normal".to_owned());
    def.p_pr = vec![OoxmlProperty::val("outlineLvl", (level - 1).to_string())];
    def.r_pr = vec![OoxmlProperty::flag("b")];
    session
        .apply_style_op(StyleOp::CreateStyle(def), TransactionOptions::interactive())
        .expect("create heading style");
}

mod style_inspector_formats;
mod visible_ribbon_tabs;
