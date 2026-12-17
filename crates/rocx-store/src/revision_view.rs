use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{
    EngineError, MarkupFilter, MarkupViewMode, PartId, ProtectionPasswordTuple,
    ProtectionPasswordVerifier, RevisionKind, SecretCredential, sanitize_hyperlink_url,
};
use serde::{Deserialize, Serialize};

use crate::errors::StoreError;
use crate::namespaces::{W16CEX_NS, W16CID_NS, W16SE_NS, XmlNamespace};
use crate::opc::{
    CONTENT_TYPE_COMMENTS, REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED,
    REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_COMMENTS_IDS, REL_TYPE_HYPERLINK, REL_TYPE_NUMBERING,
    REL_TYPE_SETTINGS, TargetMode,
};
use crate::opc_names::{part_name_key, resolve_internal_target};
use crate::package::OoxmlPackage;
use crate::tree::{NodeKind, OoxmlElement, OoxmlNode, OoxmlPart};

const MAX_INLINE_DEPTH: usize = 32;
const MAX_COMMENT_SCAN_PARTS: usize = 512;
const MAX_COMMENT_SCAN_VISITED: usize = 50_000;
const MAX_COMMENT_PARAS: usize = 1_024;
const MAX_COMMENT_SPANS: usize = 4_096;
const MAX_COMMENT_REACTIONS: usize = 1_024;
const MAX_VALID_PARA_ID: u32 = 0x7FFF_FFFE;

const PASSWORD_ATTRIBUTES: &[&str] = &[
    "hash",
    "salt",
    "algorithmName",
    "hashValue",
    "saltValue",
    "spinCount",
    "cryptProviderType",
    "cryptAlgorithmClass",
    "cryptAlgorithmType",
    "cryptAlgorithmSid",
    "cryptSpinCount",
    "cryptProvider",
    "algIdExt",
    "algIdExtSource",
    "cryptProviderTypeExt",
    "cryptProviderTypeExtSource",
];

/// Document tracking settings read from `word/settings.xml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct TrackingSettings {
    /// `<w:trackRevisions/>` active flag.
    pub track_revisions: bool,
    /// `<w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>`.
    pub restricted_to_tracked_changes: bool,
    /// `<w:documentProtection w:edit="forms" w:enforcement="1"/>`.
    pub restricted_to_forms: bool,
    /// `<w:documentProtection w:edit="readOnly" w:enforcement="1"/>`.
    pub restricted_to_read_only: bool,
    /// `<w:documentProtection w:edit="comments" w:enforcement="1"/>`.
    pub restricted_to_comments: bool,
    /// `<w:doNotTrackMoves/>`.
    pub do_not_track_moves: bool,
    /// `<w:doNotTrackFormatting/>`.
    pub do_not_track_formatting: bool,
}

/// `ST_DocProtect` edit restriction kind from `<w:documentProtection/@w:edit>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DocumentProtectionEdit {
    /// No protection restriction.
    #[default]
    None,
    /// Document is read-only.
    ReadOnly,
    /// Only comments are allowed.
    Comments,
    /// Only tracked changes are allowed.
    TrackedChanges,
    /// Only form fields / unlocked SDTs may be edited.
    Forms,
}

impl DocumentProtectionEdit {
    fn from_wml(raw: &str) -> Self {
        match raw {
            "readOnly" => Self::ReadOnly,
            "comments" => Self::Comments,
            "trackedChanges" => Self::TrackedChanges,
            "forms" => Self::Forms,
            _ => Self::None,
        }
    }

    /// Returns the OOXML `ST_DocProtect` attribute string for this mode.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::ReadOnly => "readOnly",
            Self::Comments => "comments",
            Self::TrackedChanges => "trackedChanges",
            Self::Forms => "forms",
        }
    }
}

/// Document protection state read from `word/settings.xml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct DocumentProtection {
    /// Requested protection mode (`@w:edit`).
    pub edit: DocumentProtectionEdit,
    /// Whether `@w:enforcement` puts the restriction into force.
    pub enforced: bool,
    /// Whether `AG_Password` attributes are present.
    pub password: bool,
}

/// Inline run formatting attributes carried by a [`CommentRichSpan`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentRunStyle {
    /// Bold formatting (`<w:b/>`).
    pub bold: bool,
    /// Italic formatting (`<w:i/>`).
    pub italic: bool,
    /// Underline formatting (`<w:u/>`, excluding `w:val="none"`).
    pub underline: bool,
    /// Optional 6-hex uppercase RGB color (`<w:color w:val="..."/>`).
    pub color: Option<String>,
    /// Optional font family (`<w:rFonts w:ascii="..." / w:hAnsi="..."/>`).
    pub font_family: Option<String>,
}

/// One inline text span inside a [`CommentRichParagraph`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentRichSpan {
    /// Projected UTF-8 text of this span.
    pub text: String,
    /// Run formatting properties.
    pub style: CommentRunStyle,
    /// Sanitized external hyperlink URL resolved via `word/_rels/comments.xml.rels`, if any.
    pub hyperlink_url: Option<String>,
    /// Internal bookmark anchor (`w:anchor`), if any.
    pub hyperlink_anchor: Option<String>,
}

/// List kind for a comment list paragraph (`<w:numPr>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum CommentListKind {
    /// Unordered bullet list.
    #[default]
    Bullet,
    /// Ordered/numbered list.
    Ordered,
}

/// List marker metadata for a paragraph inside a comment body.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentListMarker {
    /// Bullet vs ordered list classification.
    pub kind: CommentListKind,
    /// Zero-based list nesting level (`0..=8`).
    pub ilvl: u8,
    /// Optional `w:numId` string.
    pub num_id: Option<String>,
    /// Display list prefix (for example `"•"` or `"1."`).
    pub marker_text: String,
}

/// One structured paragraph inside a rich comment body.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentRichParagraph {
    /// Optional `w14:paraId` attribute on this `<w:p>`.
    pub para_id: Option<String>,
    /// Optional list marker metadata when `<w:pPr>/<w:numPr>` is present.
    pub list: Option<CommentListMarker>,
    /// Ordered formatted inline spans within this paragraph.
    pub spans: Vec<CommentRichSpan>,
}

/// Structured `@mention` reference inside a comment body.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentMention {
    /// Display text (for example `"@Alice"`).
    pub display: String,
    /// Optional URI or mailto handle (for example `"mailto:alice@example.com"`).
    pub handle: Option<String>,
    /// Optional target user identifier (`w16se:userId` / email).
    pub user_id: Option<String>,
    /// Zero-based paragraph index inside the comment body.
    pub paragraph_index: usize,
    /// UTF-16 start offset within that paragraph's plain text.
    pub utf16_start: usize,
    /// UTF-16 end offset within that paragraph's plain text.
    pub utf16_end: usize,
}

/// Word modern comment task state (`w16cex` task metadata).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentTaskState {
    /// Whether this comment is marked as an actionable task.
    pub is_task: bool,
    /// Whether the task item is marked completed.
    pub done: bool,
    /// Optional task assignee display name.
    pub assignee: Option<String>,
    /// Optional assignee user identifier.
    pub assignee_user_id: Option<String>,
    /// Optional identity provider identifier.
    pub provider_id: Option<String>,
    /// Optional task title/summary.
    pub title: Option<String>,
}

/// One reaction entry attached to a modern comment (`w16cex` / `w16se`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentReaction {
    /// Reaction emoji or type token (for example `"👍"` or `"like"`).
    pub reaction_type: String,
    /// Display name of the reacting author.
    pub author: String,
    /// Optional user identifier (`userId`).
    pub user_id: Option<String>,
    /// Optional identity provider identifier (`providerId`).
    pub provider_id: Option<String>,
    /// Optional ISO-8601 UTC timestamp (`dateUtc`).
    pub date_utc: Option<String>,
}

/// Read-only summary of one comment in `word/comments.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentSummary {
    /// Comment `w:id`.
    pub id: String,
    /// Author name (`w:author`).
    pub author: String,
    /// Author initials (`w:initials`).
    pub initials: Option<String>,
    /// Authored ISO timestamp (`w:date`).
    pub date: Option<String>,
    /// Projected plain text of the comment body.
    pub text: String,
    /// Uppercased `w14:paraId` of the last paragraph in the comment body.
    pub para_id: Option<String>,
    /// Parent comment `w:id` (`@w16cid:parentId` or `commentsExtended.xml` thread link).
    pub parent_comment_id: Option<String>,
    /// Whether `commentsExtended.xml` marks this thread done (`@w15:done`).
    pub done: bool,
    /// Story part containing the comment anchor markers, if present.
    pub anchored_part: Option<PartId>,
    /// Durable 8-hex comment identifier from `word/commentsIds.xml`, if present.
    pub durable_id: Option<String>,
    /// Structured multi-paragraph rich body content.
    pub rich_paragraphs: Vec<CommentRichParagraph>,
    /// Structured `@mention` spans detected in the comment body/metadata.
    pub mentions: Vec<CommentMention>,
    /// Modern comment task state from `word/commentsExtensible.xml`, if any.
    pub task: Option<CommentTaskState>,
    /// Modern comment reactions from `word/commentsExtensible.xml`.
    pub reactions: Vec<CommentReaction>,
}

fn settings_part_of(pkg: &OoxmlPackage) -> Option<&OoxmlPart> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_SETTINGS
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
        {
            return Some(part);
        }
    }
    PartId::new("word/settings.xml")
        .ok()
        .and_then(|id| pkg.part(&id))
}

fn settings_child<'a>(root: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    root.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
        .map(std::sync::Arc::as_ref)
}

fn settings_on_off(root: &OoxmlElement, local: &str) -> bool {
    let Some(elem) = settings_child(root, local) else {
        return false;
    };
    match elem.wml_attr("val") {
        None => true,
        Some(v) => !matches!(v, "0" | "false" | "off"),
    }
}

fn protection_has_password(elem: &OoxmlElement) -> bool {
    elem.attributes.iter().any(|attr| {
        attr.namespace == XmlNamespace::Wml
            && PASSWORD_ATTRIBUTES.contains(&attr.local_name.as_ref())
            && !attr.value.is_empty()
    })
}

/// Reads `<w:documentProtection>` directly from a `word/settings.xml` root element.
#[must_use]
pub fn read_document_protection_from_element(settings_root: &OoxmlElement) -> DocumentProtection {
    let Some(elem) = settings_child(settings_root, "documentProtection") else {
        return DocumentProtection::default();
    };
    let edit = elem.wml_attr("edit").map_or(
        DocumentProtectionEdit::None,
        DocumentProtectionEdit::from_wml,
    );
    let password = protection_has_password(elem);
    if edit == DocumentProtectionEdit::None {
        return DocumentProtection {
            edit,
            enforced: false,
            password,
        };
    }
    let enforced = elem
        .wml_attr("enforcement")
        .is_some_and(|v| !matches!(v, "0" | "false" | "off"));
    DocumentProtection {
        edit,
        enforced,
        password,
    }
}

/// Reads tracking settings directly from a `word/settings.xml` root element.
#[must_use]
pub fn read_tracking_settings_from_element(settings_root: &OoxmlElement) -> TrackingSettings {
    let prot = read_document_protection_from_element(settings_root);
    TrackingSettings {
        track_revisions: settings_on_off(settings_root, "trackRevisions"),
        restricted_to_tracked_changes: prot.enforced
            && prot.edit == DocumentProtectionEdit::TrackedChanges,
        restricted_to_forms: prot.enforced && prot.edit == DocumentProtectionEdit::Forms,
        restricted_to_read_only: prot.enforced && prot.edit == DocumentProtectionEdit::ReadOnly,
        restricted_to_comments: prot.enforced && prot.edit == DocumentProtectionEdit::Comments,
        do_not_track_moves: settings_on_off(settings_root, "doNotTrackMoves"),
        do_not_track_formatting: settings_on_off(settings_root, "doNotTrackFormatting"),
    }
}

/// Reads tracking settings from `pkg`'s `word/settings.xml`.
#[must_use]
pub fn read_tracking_settings(pkg: &OoxmlPackage) -> TrackingSettings {
    settings_part_of(pkg).map_or_else(TrackingSettings::default, |part| {
        read_tracking_settings_from_element(&part.root)
    })
}

/// Reads `<w:documentProtection>` from `pkg`'s `word/settings.xml`.
#[must_use]
pub fn read_document_protection(pkg: &OoxmlPackage) -> DocumentProtection {
    settings_part_of(pkg).map_or_else(DocumentProtection::default, |part| {
        read_document_protection_from_element(&part.root)
    })
}

/// Reads `<w:formProt>` on a `<w:sectPr>` element.
///
/// Returns `None` when `<w:formProt>` is absent (inheriting document-level `edit="forms"`),
/// `Some(true)` when enabled (`<w:formProt/>` or `w:val="1"/"true"/"on"`), and `Some(false)`
/// when explicitly disabled (`w:val="0"/"false"/"off"`).
#[must_use]
pub fn read_section_form_protection(sect_pr: &OoxmlElement) -> Option<bool> {
    let fp = sect_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("formProt"))?;
    Some(fp.wml_attr("val").is_none_or(|v| {
        !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        )
    }))
}

/// Returns `true` when document protection enforces `edit="forms"` and `sect_pr` does not
/// explicitly disable form protection via `<w:formProt w:val="0"/>`.
#[must_use]
pub fn is_section_forms_protected(pkg: &OoxmlPackage, sect_pr: Option<&OoxmlElement>) -> bool {
    let prot = read_document_protection(pkg);
    if !prot.enforced || prot.edit != DocumentProtectionEdit::Forms {
        return false;
    }
    sect_pr
        .and_then(read_section_form_protection)
        .unwrap_or(true)
}

fn non_empty_wml_attr(elem: &OoxmlElement, local: &str) -> Option<String> {
    elem.wml_attr(local)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
}

fn parse_u32_wml_attr(elem: &OoxmlElement, local: &str) -> Option<u32> {
    elem.wml_attr(local)?.trim().parse::<u32>().ok()
}

fn extract_ag_password_tuple(elem: &OoxmlElement) -> Option<ProtectionPasswordTuple> {
    let tuple = ProtectionPasswordTuple {
        algorithm_name: non_empty_wml_attr(elem, "algorithmName"),
        crypt_provider_type: non_empty_wml_attr(elem, "cryptProviderType"),
        crypt_algorithm_class: non_empty_wml_attr(elem, "cryptAlgorithmClass"),
        crypt_algorithm_type: non_empty_wml_attr(elem, "cryptAlgorithmType"),
        crypt_algorithm_sid: parse_u32_wml_attr(elem, "cryptAlgorithmSid"),
        spin_count: parse_u32_wml_attr(elem, "spinCount")
            .or_else(|| parse_u32_wml_attr(elem, "cryptSpinCount")),
        hash_b64: non_empty_wml_attr(elem, "hashValue"),
        salt_b64: non_empty_wml_attr(elem, "saltValue"),
        legacy_hash: non_empty_wml_attr(elem, "hash"),
        legacy_salt: non_empty_wml_attr(elem, "salt"),
    };
    (!tuple.is_empty()).then_some(tuple)
}

fn read_protection_tuple_by_name(
    settings_root: &OoxmlElement,
    local: &str,
) -> Option<ProtectionPasswordTuple> {
    let elem = settings_child(settings_root, local)?;
    extract_ag_password_tuple(elem)
}

/// Reads the `AG_Password` attribute tuple from `<w:documentProtection>` in `settings_root`.
#[must_use]
pub fn read_document_protection_password_from_element(
    settings_root: &OoxmlElement,
) -> Option<ProtectionPasswordTuple> {
    read_protection_tuple_by_name(settings_root, "documentProtection")
}

/// Reads the `AG_Password` attribute tuple from `<w:documentProtection>` in `pkg`'s `word/settings.xml`.
#[must_use]
pub fn read_document_protection_password(pkg: &OoxmlPackage) -> Option<ProtectionPasswordTuple> {
    settings_part_of(pkg).and_then(|part| read_document_protection_password_from_element(&part.root))
}

/// Reads the `AG_Password` attribute tuple from `<w:writeProtection>` in `pkg`'s `word/settings.xml`.
#[must_use]
pub fn read_write_protection_password(pkg: &OoxmlPackage) -> Option<ProtectionPasswordTuple> {
    settings_part_of(pkg).and_then(|part| read_protection_tuple_by_name(&part.root, "writeProtection"))
}

fn verify_optional_tuple(
    tuple: Option<ProtectionPasswordTuple>,
    credential: &SecretCredential,
    verifier: Option<&dyn ProtectionPasswordVerifier>,
) -> Result<bool, EngineError> {
    let (Some(tuple), Some(verifier)) = (tuple, verifier) else {
        return Ok(false);
    };
    verifier.verify_password(&tuple, credential)
}

/// Verifies `credential` against `<w:documentProtection>` `AG_Password` attributes using
/// `verifier`, failing closed (`Ok(false)`) when no password or verifier is present.
pub fn verify_document_protection_password(
    pkg: &OoxmlPackage,
    credential: &SecretCredential,
    verifier: Option<&dyn ProtectionPasswordVerifier>,
) -> Result<bool, EngineError> {
    verify_optional_tuple(read_document_protection_password(pkg), credential, verifier)
}

/// Verifies `credential` against `<w:writeProtection>` `AG_Password` attributes using
/// `verifier`, failing closed (`Ok(false)`) when no password or verifier is present.
pub fn verify_write_protection_password(
    pkg: &OoxmlPackage,
    credential: &SecretCredential,
    verifier: Option<&dyn ProtectionPasswordVerifier>,
) -> Result<bool, EngineError> {
    verify_optional_tuple(read_write_protection_password(pkg), credential, verifier)
}

/// Reads `<w:documentProtection>` and optionally verifies `credential` with `verifier`.
///
/// Always keeps the fail-closed unverified default (`verified == false`) when no verifier or
/// credential is supplied.
pub fn read_document_protection_with_verifier(
    pkg: &OoxmlPackage,
    credential: Option<&SecretCredential>,
    verifier: Option<&dyn ProtectionPasswordVerifier>,
) -> Result<(DocumentProtection, bool), EngineError> {
    let prot = read_document_protection(pkg);
    if !prot.password {
        return Ok((prot, false));
    }
    let Some(cred) = credential else {
        return Ok((prot, false));
    };
    let verified = verify_document_protection_password(pkg, cred, verifier)?;
    Ok((prot, verified))
}

fn is_transparent_generic_inline(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "smartTag" | "dir" | "bdo" | "customXml"
        )
}

fn is_custom_xml_range_start(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "customXmlInsRangeStart"
                | "customXmlDelRangeStart"
                | "customXmlMoveFromRangeStart"
                | "customXmlMoveToRangeStart"
        )
}

fn is_custom_xml_range_marker(elem: &OoxmlElement) -> bool {
    is_custom_xml_range_start(elem)
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "customXmlInsRangeEnd"
                    | "customXmlDelRangeEnd"
                    | "customXmlMoveFromRangeEnd"
                    | "customXmlMoveToRangeEnd"
            ))
}

fn is_skipped_in_final_text(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::DeletedText
            | NodeKind::InstrText
            | NodeKind::FldChar
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
        || is_custom_xml_range_marker(elem)
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "del" | "moveFrom" | "delText" | "delInstrText" | "instrText" | "fldChar"
            ))
}

fn push_final_char(ch: char, out: &mut Option<&mut String>, utf16_len: &mut usize) {
    if let Some(buf) = out.as_deref_mut() {
        buf.push(ch);
    }
    *utf16_len = utf16_len.saturating_add(ch.len_utf16());
}

fn walk_final_inline_children(
    children: &[OoxmlNode],
    depth: usize,
    mut out: Option<&mut String>,
    utf16_len: &mut usize,
) {
    for child in children {
        if let Some(elem) = child.as_element() {
            walk_final_inline_elem(elem, depth + 1, out.as_deref_mut(), utf16_len);
        }
    }
}

fn is_mention_element(elem: &OoxmlElement) -> bool {
    elem.local_name.as_ref() == "mention"
        && matches!(elem.namespace.as_str(), W16SE_NS | W16CEX_NS)
}

fn attr_by_local<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

fn walk_generic_final_inline(
    elem: &OoxmlElement,
    depth: usize,
    mut out: Option<&mut String>,
    utf16_len: &mut usize,
) {
    if elem.is_wml("noBreakHyphen") {
        push_final_char('\u{2011}', &mut out, utf16_len);
    } else if elem.is_wml("softHyphen") {
        push_final_char('\u{00AD}', &mut out, utf16_len);
    } else if elem.is_wml("sym") {
        push_final_char('(', &mut out, utf16_len);
    } else if is_mention_element(elem) {
        if elem.children.iter().any(|c| c.as_element().is_some()) {
            walk_final_inline_children(&elem.children, depth, out, utf16_len);
        } else if let Some(label) = attr_by_local(elem, "display")
            .or_else(|| attr_by_local(elem, "label"))
            .or_else(|| attr_by_local(elem, "text"))
        {
            if let Some(buf) = out.as_deref_mut() {
                buf.push_str(label);
            }
            *utf16_len = utf16_len.saturating_add(label.encode_utf16().count());
        }
    } else if elem.is_wml("r")
        || elem.is_wml("ins")
        || elem.is_wml("moveTo")
        || is_transparent_generic_inline(elem)
    {
        walk_final_inline_children(&elem.children, depth, out, utf16_len);
    }
}

fn walk_final_inline_elem(
    elem: &OoxmlElement,
    depth: usize,
    mut out: Option<&mut String>,
    utf16_len: &mut usize,
) {
    if depth > MAX_INLINE_DEPTH || is_skipped_in_final_text(elem) {
        return;
    }
    match elem.kind {
        NodeKind::Text => {
            for child in &elem.children {
                if let Some(t) = child.as_text() {
                    if let Some(buf) = out.as_deref_mut() {
                        buf.push_str(&t.value);
                    }
                    *utf16_len = utf16_len.saturating_add(t.value.encode_utf16().count());
                }
            }
        }
        NodeKind::Tab => push_final_char('\t', &mut out, utf16_len),
        NodeKind::HardBreak => {
            let ch = if elem.local_name.as_ref() != "cr" && elem.wml_attr("type") == Some("page") {
                '\u{000C}'
            } else {
                '\n'
            };
            push_final_char(ch, &mut out, utf16_len);
        }
        NodeKind::Drawing | NodeKind::EmbeddedObject | NodeKind::NoteReference | NodeKind::Ruby => {
            push_final_char('\u{FFFC}', &mut out, utf16_len);
        }
        NodeKind::ContentControl => {
            if let Some(content) =
                elem.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| {
                        c.kind == NodeKind::ContentControlContent
                            || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
                    })
            {
                walk_final_inline_children(&content.children, depth, out, utf16_len);
            }
        }
        NodeKind::Run
        | NodeKind::RevisionInsert
        | NodeKind::RevisionMoveTo
        | NodeKind::Hyperlink
        | NodeKind::FldSimple => {
            walk_final_inline_children(&elem.children, depth, out, utf16_len);
        }
        NodeKind::Generic => walk_generic_final_inline(elem, depth, out, utf16_len),
        _ => {}
    }
}

/// Projects Final ("No Markup") plain text for `paragraph`.
#[must_use]
pub fn project_final_paragraph_text(paragraph: &OoxmlElement) -> String {
    let mut out = String::new();
    let mut utf16_len = 0usize;
    for child in &paragraph.children {
        if let Some(elem) = child.as_element() {
            walk_final_inline_elem(elem, 0, Some(&mut out), &mut utf16_len);
        }
    }
    out
}

fn is_property_revision_element(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "pPrChange"
                | "rPrChange"
                | "tblPrChange"
                | "tblPrExChange"
                | "trPrChange"
                | "tcPrChange"
                | "sectPrChange"
                | "tblGridChange"
        )
}

fn is_cell_or_numbering_revision(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "cellIns" | "cellDel" | "cellMerge" | "numberingChange"
        )
}

fn is_property_container(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties | NodeKind::RunProperties | NodeKind::TableProperties
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "pPr" | "rPr" | "tblPr" | "tblPrEx" | "trPr" | "tcPr" | "numPr" | "sectPr"
        ))
}

fn elem_has_revision_markup(elem: &OoxmlElement, inside_props: bool, depth: usize) -> bool {
    if depth > MAX_INLINE_DEPTH {
        return false;
    }
    if elem.kind.is_content_revision_kind()
        || matches!(
            elem.kind,
            NodeKind::DeletedText
                | NodeKind::MoveFromRangeStart
                | NodeKind::MoveFromRangeEnd
                | NodeKind::MoveToRangeStart
                | NodeKind::MoveToRangeEnd
        )
        || is_property_revision_element(elem)
        || is_cell_or_numbering_revision(elem)
        || is_custom_xml_range_marker(elem)
    {
        return true;
    }
    if elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "ins" | "del" | "moveFrom" | "moveTo" | "delText" | "delInstrText"
        )
    {
        return true;
    }
    // Do not cross into hosted textbox stories inside a drawing.
    if elem.is_wml("txbxContent") {
        return false;
    }
    let next_in_props = inside_props || is_property_container(elem);
    elem.children.iter().any(|child| {
        child
            .as_element()
            .is_some_and(|e| elem_has_revision_markup(e, next_in_props, depth + 1))
    })
}

/// Returns `true` when `paragraph` contains any revision markup.
#[must_use]
pub fn paragraph_has_revision_markup(paragraph: &OoxmlElement) -> bool {
    paragraph.children.iter().any(|child| {
        child
            .as_element()
            .is_some_and(|e| elem_has_revision_markup(e, false, 0))
    })
}

fn utf16_len_in_final(elem: &OoxmlElement, depth: usize) -> usize {
    let mut utf16_len = 0usize;
    walk_final_inline_elem(elem, depth, None, &mut utf16_len);
    utf16_len
}

fn span_intersects(q_start: usize, q_end: usize, s_start: usize, s_end: usize) -> bool {
    if q_start == q_end {
        s_start <= q_start && q_start <= s_end
    } else if s_start == s_end {
        q_start < s_start && q_end > s_start
    } else {
        q_start < s_end && q_end > s_start
    }
}

fn is_inline_revision_wrapper(elem: &OoxmlElement) -> bool {
    elem.kind.is_content_revision_kind()
        || matches!(
            elem.kind,
            NodeKind::MoveFromRangeStart
                | NodeKind::MoveFromRangeEnd
                | NodeKind::MoveToRangeStart
                | NodeKind::MoveToRangeEnd
        )
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "ins" | "del" | "moveFrom" | "moveTo"
            ))
}

fn scan_revision_span_touch(
    elem: &OoxmlElement,
    q_start: usize,
    q_end: usize,
    cursor: &mut usize,
    depth: usize,
) -> bool {
    if depth > MAX_INLINE_DEPTH {
        return false;
    }
    if is_inline_revision_wrapper(elem) {
        let span_start = *cursor;
        let span_len = utf16_len_in_final(elem, depth + 1);
        let span_end = span_start.saturating_add(span_len);
        *cursor = span_end;
        return span_intersects(q_start, q_end, span_start, span_end);
    }
    if elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r")) {
        let has_rev_child = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| {
                c.kind == NodeKind::DeletedText
                    || (c.kind == NodeKind::Generic && c.is_wml("delText"))
                    || (is_property_container(c) && elem_has_revision_markup(c, true, depth + 1))
            });
        let unit_len = utf16_len_in_final(elem, depth);
        let start = *cursor;
        *cursor = start.saturating_add(unit_len);
        return has_rev_child && span_intersects(q_start, q_end, start, *cursor);
    }
    if elem.kind == NodeKind::Hyperlink || elem.kind == NodeKind::FldSimple {
        for child in &elem.children {
            if let Some(child_elem) = child.as_element()
                && scan_revision_span_touch(child_elem, q_start, q_end, cursor, depth + 1)
            {
                return true;
            }
        }
        return false;
    }
    if elem.kind == NodeKind::ContentControl {
        for child in &elem.children {
            if let Some(content) = child.as_element()
                && (content.kind == NodeKind::ContentControlContent
                    || (content.kind == NodeKind::Generic && content.is_wml("sdtContent")))
            {
                for inner in &content.children {
                    if let Some(inner_elem) = inner.as_element()
                        && scan_revision_span_touch(inner_elem, q_start, q_end, cursor, depth + 1)
                    {
                        return true;
                    }
                }
            }
        }
        return false;
    }
    if is_transparent_generic_inline(elem) {
        for child in &elem.children {
            if let Some(child_elem) = child.as_element()
                && scan_revision_span_touch(child_elem, q_start, q_end, cursor, depth + 1)
            {
                return true;
            }
        }
        return false;
    }
    *cursor = (*cursor).saturating_add(utf16_len_in_final(elem, depth));
    false
}

/// Returns `true` when `[start_utf16, end_utf16]` intersects any revision-wrapped span in `paragraph`.
#[must_use]
pub fn paragraph_touches_revision_span(
    paragraph: &OoxmlElement,
    start_utf16: usize,
    end_utf16: usize,
) -> bool {
    let q_start = start_utf16.min(end_utf16);
    let q_end = start_utf16.max(end_utf16);
    let mut cursor = 0usize;
    for child in &paragraph.children {
        if let Some(elem) = child.as_element()
            && scan_revision_span_touch(elem, q_start, q_end, &mut cursor, 0)
        {
            return true;
        }
    }
    false
}

fn find_related_part<'a>(
    pkg: &'a OoxmlPackage,
    owner: Option<&PartId>,
    rel_type: &str,
    expected_content_type: Option<&str>,
) -> Option<&'a OoxmlPart> {
    for rel in pkg.relationships().for_owner(owner) {
        if rel.rel_type != rel_type || rel.target_mode != TargetMode::Internal {
            continue;
        }
        let Ok(target) = resolve_internal_target(owner, &rel.raw_target) else {
            continue;
        };
        if let Some(part) = pkg.part(&target) {
            if let Some(expected) = expected_content_type
                && part.content_type != expected
            {
                continue;
            }
            return Some(part);
        }
    }
    None
}

fn comments_part_of(pkg: &OoxmlPackage) -> Option<&OoxmlPart> {
    let main_id = pkg.main_part_id();
    if let Some(p) = find_related_part(
        pkg,
        Some(main_id),
        REL_TYPE_COMMENTS,
        Some(CONTENT_TYPE_COMMENTS),
    ) {
        return Some(p);
    }
    PartId::new("word/comments.xml")
        .ok()
        .and_then(|id| pkg.part(&id))
        .filter(|p| p.content_type == CONTENT_TYPE_COMMENTS)
}

#[derive(Debug, Clone)]
struct CommentExtThread {
    parent_para_id: Option<String>,
    done: bool,
}

#[derive(Debug, Clone, Default)]
struct CommentExtensibleData {
    task: Option<CommentTaskState>,
    reactions: Vec<CommentReaction>,
    mentions: Vec<CommentMention>,
}

fn find_comment_sidecar_part<'a>(
    pkg: &'a OoxmlPackage,
    comments_part_id: &PartId,
    rel_type: &str,
    fallback_path: &str,
) -> Option<&'a OoxmlPart> {
    let main_id = pkg.main_part_id();
    find_related_part(pkg, Some(main_id), rel_type, None)
        .or_else(|| find_related_part(pkg, Some(comments_part_id), rel_type, None))
        .or_else(|| PartId::new(fallback_path).ok().and_then(|id| pkg.part(&id)))
}

fn read_comments_extended(
    pkg: &OoxmlPackage,
    comments_part_id: &PartId,
) -> BTreeMap<String, CommentExtThread> {
    let ext_part = find_comment_sidecar_part(
        pkg,
        comments_part_id,
        REL_TYPE_COMMENTS_EXTENDED,
        "word/commentsExtended.xml",
    );
    let mut map = BTreeMap::new();
    let Some(part) = ext_part else {
        return map;
    };
    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.namespace == XmlNamespace::W15
            && elem.local_name.as_ref() == "commentEx"
            && let Some(para_id) = elem.attr(&XmlNamespace::W15, "paraId")
        {
            let parent_para_id = elem
                .attr(&XmlNamespace::W15, "paraIdParent")
                .map(str::to_ascii_uppercase);
            let done = elem
                .attr(&XmlNamespace::W15, "done")
                .is_some_and(|v| matches!(v, "1" | "true" | "on"));
            map.insert(
                para_id.to_ascii_uppercase(),
                CommentExtThread {
                    parent_para_id,
                    done,
                },
            );
        }
    }
    map
}

fn read_comments_ids(
    pkg: &OoxmlPackage,
    comments_part_id: &PartId,
) -> BTreeMap<String, (String, Option<String>)> {
    let ids_part = find_comment_sidecar_part(
        pkg,
        comments_part_id,
        REL_TYPE_COMMENTS_IDS,
        "word/commentsIds.xml",
    );
    let mut map = BTreeMap::new();
    let Some(part) = ids_part else {
        return map;
    };
    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.local_name.as_ref() == "commentId"
            && let (Some(pid), Some(did)) = (
                attr_by_local(elem, "paraId"),
                attr_by_local(elem, "durableId"),
            )
        {
            let parent = attr_by_local(elem, "parentId").map(str::to_ascii_uppercase);
            map.insert(
                pid.to_ascii_uppercase(),
                (did.to_ascii_uppercase(), parent),
            );
        }
    }
    map
}

fn is_truthy_attr(val: Option<&str>) -> bool {
    val.is_some_and(|v| matches!(v.trim(), "1" | "true" | "on"))
}

fn parse_task_from_extensible(elem: &OoxmlElement) -> Option<CommentTaskState> {
    if let Some(task_el) = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.local_name.as_ref() == "task")
    {
        return Some(CommentTaskState {
            is_task: attr_by_local(task_el, "isTask").is_none_or(|v| {
                !matches!(v.trim(), "0" | "false" | "off")
            }),
            done: is_truthy_attr(attr_by_local(task_el, "done")),
            assignee: attr_by_local(task_el, "assignee").map(str::to_owned),
            assignee_user_id: attr_by_local(task_el, "assigneeUserId")
                .or_else(|| attr_by_local(task_el, "userId"))
                .map(str::to_owned),
            provider_id: attr_by_local(task_el, "providerId").map(str::to_owned),
            title: attr_by_local(task_el, "title").map(str::to_owned),
        });
    }
    let has_task_attr = is_truthy_attr(attr_by_local(elem, "task"))
        || attr_by_local(elem, "taskDone").is_some()
        || attr_by_local(elem, "assignee").is_some();
    if !has_task_attr {
        return None;
    }
    Some(CommentTaskState {
        is_task: true,
        done: is_truthy_attr(attr_by_local(elem, "taskDone")),
        assignee: attr_by_local(elem, "assignee").map(str::to_owned),
        assignee_user_id: attr_by_local(elem, "assigneeUserId").map(str::to_owned),
        provider_id: attr_by_local(elem, "providerId").map(str::to_owned),
        title: attr_by_local(elem, "taskTitle").map(str::to_owned),
    })
}

fn parse_reaction_elem(elem: &OoxmlElement) -> Option<CommentReaction> {
    let reaction_type = attr_by_local(elem, "type")
        .or_else(|| attr_by_local(elem, "reactionType"))
        .or_else(|| attr_by_local(elem, "emoji"))?
        .to_owned();
    Some(CommentReaction {
        reaction_type,
        author: attr_by_local(elem, "author").unwrap_or("").to_owned(),
        user_id: attr_by_local(elem, "userId").map(str::to_owned),
        provider_id: attr_by_local(elem, "providerId").map(str::to_owned),
        date_utc: attr_by_local(elem, "dateUtc")
            .or_else(|| attr_by_local(elem, "date"))
            .map(str::to_owned),
    })
}

fn collect_extensible_reactions_and_mentions(
    elem: &OoxmlElement,
    data: &mut CommentExtensibleData,
) {
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        let local = ce.local_name.as_ref();
        if local == "reaction" {
            if data.reactions.len() < MAX_COMMENT_REACTIONS
                && let Some(r) = parse_reaction_elem(ce)
            {
                data.reactions.push(r);
            }
        } else if local == "reactions" {
            for inner in &ce.children {
                if data.reactions.len() >= MAX_COMMENT_REACTIONS {
                    break;
                }
                if let Some(re) = inner.as_element()
                    && re.local_name.as_ref() == "reaction"
                    && let Some(r) = parse_reaction_elem(re)
                {
                    data.reactions.push(r);
                }
            }
        } else if local == "mention"
            && data.mentions.len() < MAX_COMMENT_SPANS
            && let Some(display) = attr_by_local(ce, "display")
                .or_else(|| attr_by_local(ce, "label"))
                .or_else(|| attr_by_local(ce, "text"))
        {
            data.mentions.push(CommentMention {
                display: display.to_owned(),
                handle: attr_by_local(ce, "handle")
                    .or_else(|| attr_by_local(ce, "uri"))
                    .or_else(|| attr_by_local(ce, "email"))
                    .map(str::to_owned),
                user_id: attr_by_local(ce, "userId").map(str::to_owned),
                paragraph_index: attr_by_local(ce, "paraIndex")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(0),
                utf16_start: attr_by_local(ce, "utf16Start")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(0),
                utf16_end: attr_by_local(ce, "utf16End")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(0),
            });
        }
    }
}

fn read_comments_extensible(
    pkg: &OoxmlPackage,
    comments_part_id: &PartId,
) -> BTreeMap<String, CommentExtensibleData> {
    let cex_part = find_comment_sidecar_part(
        pkg,
        comments_part_id,
        REL_TYPE_COMMENTS_EXTENSIBLE,
        "word/commentsExtensible.xml",
    );
    let mut map = BTreeMap::new();
    let Some(part) = cex_part else {
        return map;
    };
    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.local_name.as_ref() == "commentExtensible"
            && let Some(did) = attr_by_local(elem, "durableId")
        {
            let mut data = CommentExtensibleData {
                task: parse_task_from_extensible(elem),
                ..CommentExtensibleData::default()
            };
            collect_extensible_reactions_and_mentions(elem, &mut data);
            map.insert(did.to_ascii_uppercase(), data);
        }
    }
    map
}

fn resolve_comment_hyperlinks(
    pkg: &OoxmlPackage,
    comments_part_id: &PartId,
) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for rel in pkg.relationships().for_owner(Some(comments_part_id)) {
        if rel.rel_type == REL_TYPE_HYPERLINK
            && rel.target_mode == TargetMode::External
            && let Some(clean) = sanitize_hyperlink_url(&rel.raw_target)
        {
            map.insert(rel.id.clone(), clean);
        }
    }
    map
}

type CommentNumberingLevelMap = BTreeMap<String, BTreeMap<u8, (CommentListKind, String)>>;

fn read_comment_numbering_defs(pkg: &OoxmlPackage) -> CommentNumberingLevelMap {
    let main_id = pkg.main_part_id();
    let num_part = find_related_part(pkg, Some(main_id), REL_TYPE_NUMBERING, None)
        .or_else(|| PartId::new("word/numbering.xml").ok().and_then(|id| pkg.part(&id)));
    let Some(part) = num_part else {
        return BTreeMap::new();
    };
    let mut abs_levels: BTreeMap<String, BTreeMap<u8, (CommentListKind, String)>> = BTreeMap::new();
    for child in &part.root.children {
        let Some(abs) = child.as_element() else {
            continue;
        };
        if !abs.is_wml("abstractNum") {
            continue;
        }
        let Some(abs_id) = abs.wml_attr("abstractNumId") else {
            continue;
        };
        let mut levels = BTreeMap::new();
        for lvl_node in &abs.children {
            let Some(lvl) = lvl_node.as_element().filter(|e| e.is_wml("lvl")) else {
                continue;
            };
            let Some(ilvl) = lvl.wml_attr("ilvl").and_then(|v| v.parse::<u8>().ok()) else {
                continue;
            };
            let num_fmt = lvl
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("numFmt"))
                .and_then(|e| e.wml_attr("val"))
                .unwrap_or("decimal");
            let lvl_text = lvl
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("lvlText"))
                .and_then(|e| e.wml_attr("val"))
                .unwrap_or("%1.")
                .to_owned();
            let kind = if num_fmt == "bullet" {
                CommentListKind::Bullet
            } else {
                CommentListKind::Ordered
            };
            levels.insert(ilvl, (kind, lvl_text));
        }
        abs_levels.insert(abs_id.to_owned(), levels);
    }

    let mut out = BTreeMap::new();
    for child in &part.root.children {
        let Some(num) = child.as_element().filter(|e| e.is_wml("num")) else {
            continue;
        };
        let Some(num_id) = num.wml_attr("numId") else {
            continue;
        };
        let Some(abs_id) = num
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("abstractNumId"))
            .and_then(|e| e.wml_attr("val"))
        else {
            continue;
        };
        if let Some(levels) = abs_levels.get(abs_id) {
            out.insert(num_id.to_owned(), levels.clone());
        }
    }
    out
}

fn on_off_wml_flag(elem: &OoxmlElement) -> bool {
    elem.wml_attr("val")
        .is_none_or(|v| !matches!(v.trim(), "0" | "false" | "off"))
}

fn normalize_comment_hex_color(raw: &str) -> Option<String> {
    let trimmed = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if trimmed.eq_ignore_ascii_case("auto") {
        return None;
    }
    (trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| trimmed.to_ascii_uppercase())
}

fn parse_comment_run_style(run: &OoxmlElement, inherited: &CommentRunStyle) -> CommentRunStyle {
    let mut style = inherited.clone();
    let Some(rpr) = run
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::RunProperties || c.is_wml("rPr"))
    else {
        return style;
    };
    for child in &rpr.children {
        let Some(prop) = child.as_element() else {
            continue;
        };
        if prop.namespace != XmlNamespace::Wml {
            continue;
        }
        match prop.local_name.as_ref() {
            "b" => style.bold = on_off_wml_flag(prop),
            "i" => style.italic = on_off_wml_flag(prop),
            "u" => {
                style.underline = prop
                    .wml_attr("val")
                    .is_none_or(|v| !matches!(v.trim(), "none" | "0" | "false" | "off"));
            }
            "color" => {
                if let Some(val) = prop.wml_attr("val") {
                    style.color = normalize_comment_hex_color(val);
                }
            }
            "rFonts" => {
                if let Some(font) = prop.wml_attr("ascii").or_else(|| prop.wml_attr("hAnsi")) {
                    style.font_family = Some(font.to_owned());
                }
            }
            _ => {}
        }
    }
    style
}

fn parse_comment_list_marker(
    para: &OoxmlElement,
    numbering: &CommentNumberingLevelMap,
    counters: &mut BTreeMap<(String, u8), u32>,
) -> Option<CommentListMarker> {
    let ppr = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ParagraphProperties || c.is_wml("pPr"))?;
    let num_pr = ppr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("numPr"))?;
    let num_id = num_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("numId"))
        .and_then(|c| c.wml_attr("val"))
        .map(str::to_owned);
    if num_id.as_deref() == Some("0") {
        return None;
    }
    let ilvl = num_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("ilvl"))
        .and_then(|c| c.wml_attr("val"))
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(0)
        .min(8);

    let key_num_id = num_id.clone().unwrap_or_default();
    let (kind, lvl_text) = numbering
        .get(&key_num_id)
        .and_then(|m| m.get(&ilvl))
        .cloned()
        .unwrap_or_else(|| (CommentListKind::Bullet, "•".to_owned()));

    let counter = counters.entry((key_num_id, ilvl)).or_insert(0);
    *counter = counter.saturating_add(1);
    let marker_text = match kind {
        CommentListKind::Bullet => {
            if lvl_text.is_empty() || lvl_text.contains('%') {
                "•".to_owned()
            } else {
                lvl_text
            }
        }
        CommentListKind::Ordered => {
            let token = format!("%{}", usize::from(ilvl) + 1);
            if lvl_text.contains(&token) {
                lvl_text.replace(&token, &counter.to_string())
            } else {
                format!("{counter}.")
            }
        }
    };

    Some(CommentListMarker {
        kind,
        ilvl,
        num_id,
        marker_text,
    })
}

#[derive(Clone)]
struct InlineExtractState<'a> {
    style: CommentRunStyle,
    hyperlink_url: Option<String>,
    hyperlink_anchor: Option<String>,
    paragraph_index: usize,
    hyperlink_map: &'a BTreeMap<String, String>,
}

struct RichParagraphOut {
    spans: Vec<CommentRichSpan>,
    mentions: Vec<CommentMention>,
    utf16_cursor: usize,
}

impl RichParagraphOut {
    fn push_span_text(&mut self, text: &str, state: &InlineExtractState<'_>) {
        if text.is_empty() || self.spans.len() >= MAX_COMMENT_SPANS {
            return;
        }
        self.utf16_cursor = self.utf16_cursor.saturating_add(text.encode_utf16().count());
        if let Some(prev) = self.spans.last_mut()
            && prev.style == state.style
            && prev.hyperlink_url == state.hyperlink_url
            && prev.hyperlink_anchor == state.hyperlink_anchor
        {
            prev.text.push_str(text);
            return;
        }
        self.spans.push(CommentRichSpan {
            text: text.to_owned(),
            style: state.style.clone(),
            hyperlink_url: state.hyperlink_url.clone(),
            hyperlink_anchor: state.hyperlink_anchor.clone(),
        });
    }
}

fn record_mention_if_absent(
    mentions: &mut Vec<CommentMention>,
    mention: CommentMention,
) {
    if mentions.len() >= MAX_COMMENT_SPANS {
        return;
    }
    let exists = mentions.iter().any(|m| {
        m.paragraph_index == mention.paragraph_index
            && m.utf16_start == mention.utf16_start
            && m.utf16_end == mention.utf16_end
            && m.display == mention.display
    });
    if !exists {
        mentions.push(mention);
    }
}

fn collect_rich_children(
    elem: &OoxmlElement,
    depth: usize,
    state: &InlineExtractState<'_>,
    out: &mut RichParagraphOut,
) {
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_rich_inline_elem(ce, depth + 1, state, out);
        }
    }
}

fn extract_newly_appended_span_text(
    spans: &[CommentRichSpan],
    before_span_count: usize,
    before_last_len: usize,
) -> String {
    let mut text = String::new();
    if before_span_count > 0
        && let Some(prev) = spans.get(before_span_count - 1)
        && before_last_len < prev.text.len()
    {
        text.push_str(&prev.text[before_last_len..]);
    }
    for s in spans.get(before_span_count..).unwrap_or(&[]) {
        text.push_str(&s.text);
    }
    text
}

fn collect_rich_hyperlink_elem(
    elem: &OoxmlElement,
    depth: usize,
    state: &InlineExtractState<'_>,
    out: &mut RichParagraphOut,
) {
    let mut link_state = state.clone();
    if let Some(rid) = elem.attr(&XmlNamespace::Rels, "id") {
        link_state.hyperlink_url = state.hyperlink_map.get(rid).cloned();
    }
    if let Some(anchor) = elem.wml_attr("anchor").filter(|a| !a.is_empty()) {
        link_state.hyperlink_anchor = Some(anchor.to_owned());
    }
    let span_start = out.utf16_cursor;
    let before_span_count = out.spans.len();
    let before_last_len = out.spans.last().map_or(0, |s| s.text.len());
    collect_rich_children(elem, depth, &link_state, out);
    let span_end = out.utf16_cursor;
    let is_mailto = link_state
        .hyperlink_url
        .as_deref()
        .is_some_and(|u| u.to_ascii_lowercase().starts_with("mailto:"));
    if is_mailto && span_end > span_start {
        let display = extract_newly_appended_span_text(&out.spans, before_span_count, before_last_len);
        let user_id = link_state
            .hyperlink_url
            .as_deref()
            .and_then(|u| u.get(7..))
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        record_mention_if_absent(
            &mut out.mentions,
            CommentMention {
                display,
                handle: link_state.hyperlink_url.clone(),
                user_id,
                paragraph_index: state.paragraph_index,
                utf16_start: span_start,
                utf16_end: span_end,
            },
        );
    }
}

fn collect_rich_mention_elem(
    elem: &OoxmlElement,
    depth: usize,
    state: &InlineExtractState<'_>,
    out: &mut RichParagraphOut,
) {
    let span_start = out.utf16_cursor;
    let before_span_count = out.spans.len();
    let before_last_len = out.spans.last().map_or(0, |s| s.text.len());
    if elem.children.iter().any(|c| c.as_element().is_some()) {
        collect_rich_children(elem, depth, state, out);
    } else if let Some(label) = attr_by_local(elem, "display")
        .or_else(|| attr_by_local(elem, "label"))
        .or_else(|| attr_by_local(elem, "text"))
    {
        out.push_span_text(label, state);
    }
    let span_end = out.utf16_cursor;
    let child_text = extract_newly_appended_span_text(&out.spans, before_span_count, before_last_len);
    let display = attr_by_local(elem, "display")
        .or_else(|| attr_by_local(elem, "label"))
        .or_else(|| attr_by_local(elem, "text"))
        .map(str::to_owned)
        .unwrap_or(child_text);
    if !display.is_empty() || span_end > span_start {
        record_mention_if_absent(
            &mut out.mentions,
            CommentMention {
                display,
                handle: attr_by_local(elem, "handle")
                    .or_else(|| attr_by_local(elem, "uri"))
                    .or_else(|| attr_by_local(elem, "email"))
                    .map(str::to_owned),
                user_id: attr_by_local(elem, "userId").map(str::to_owned),
                paragraph_index: state.paragraph_index,
                utf16_start: span_start,
                utf16_end: span_end,
            },
        );
    }
}

fn collect_rich_generic_elem(
    elem: &OoxmlElement,
    depth: usize,
    state: &InlineExtractState<'_>,
    out: &mut RichParagraphOut,
) {
    if elem.is_wml("noBreakHyphen") {
        out.push_span_text("\u{2011}", state);
    } else if elem.is_wml("softHyphen") {
        out.push_span_text("\u{00AD}", state);
    } else if elem.is_wml("sym") {
        out.push_span_text("(", state);
    } else if elem.is_wml("ins") || elem.is_wml("moveTo") || is_transparent_generic_inline(elem) {
        collect_rich_children(elem, depth, state, out);
    }
}

fn collect_rich_inline_elem(
    elem: &OoxmlElement,
    depth: usize,
    state: &InlineExtractState<'_>,
    out: &mut RichParagraphOut,
) {
    if depth > MAX_INLINE_DEPTH || is_skipped_in_final_text(elem) {
        return;
    }
    if elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r")) {
        let mut run_state = state.clone();
        run_state.style = parse_comment_run_style(elem, &state.style);
        collect_rich_children(elem, depth, &run_state, out);
        return;
    }
    if elem.kind == NodeKind::Hyperlink || elem.is_wml("hyperlink") {
        collect_rich_hyperlink_elem(elem, depth, state, out);
        return;
    }
    if is_mention_element(elem) {
        collect_rich_mention_elem(elem, depth, state, out);
        return;
    }

    match elem.kind {
        NodeKind::Text => {
            for child in &elem.children {
                if let Some(t) = child.as_text() {
                    out.push_span_text(&t.value, state);
                }
            }
        }
        NodeKind::Tab => out.push_span_text("\t", state),
        NodeKind::HardBreak => {
            let s = if elem.local_name.as_ref() != "cr" && elem.wml_attr("type") == Some("page") {
                "\u{000C}"
            } else {
                "\n"
            };
            out.push_span_text(s, state);
        }
        NodeKind::Drawing | NodeKind::EmbeddedObject | NodeKind::NoteReference | NodeKind::Ruby => {
            out.push_span_text("\u{FFFC}", state);
        }
        NodeKind::ContentControl => {
            if let Some(content) = elem.children.iter().filter_map(OoxmlNode::as_element).find(|c| {
                c.kind == NodeKind::ContentControlContent
                    || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
            }) {
                collect_rich_children(content, depth, state, out);
            }
        }
        NodeKind::RevisionInsert | NodeKind::RevisionMoveTo | NodeKind::FldSimple => {
            collect_rich_children(elem, depth, state, out);
        }
        NodeKind::Generic => collect_rich_generic_elem(elem, depth, state, out),
        _ => {}
    }
}

fn extract_comment_rich_body(
    comment_elem: &OoxmlElement,
    hyperlink_map: &BTreeMap<String, String>,
    numbering: &CommentNumberingLevelMap,
) -> (Vec<CommentRichParagraph>, Vec<CommentMention>, Option<String>, String) {
    let mut rich_paragraphs = Vec::new();
    let mut mentions = Vec::new();
    let mut plain_lines = Vec::new();
    let mut last_para_id = None;
    let mut list_counters = BTreeMap::new();

    for inner in &comment_elem.children {
        if rich_paragraphs.len() >= MAX_COMMENT_PARAS {
            break;
        }
        let Some(para) = inner.as_element() else {
            continue;
        };
        if para.kind != NodeKind::Paragraph {
            continue;
        }
        let p_idx = rich_paragraphs.len();
        let pid = para
            .attr(&XmlNamespace::W14, "paraId")
            .map(str::to_ascii_uppercase);
        if let Some(ref p) = pid {
            last_para_id = Some(p.clone());
        }
        let list = parse_comment_list_marker(para, numbering, &mut list_counters);
        let state = InlineExtractState {
            style: CommentRunStyle::default(),
            hyperlink_url: None,
            hyperlink_anchor: None,
            paragraph_index: p_idx,
            hyperlink_map,
        };
        let mut out = RichParagraphOut {
            spans: Vec::new(),
            mentions: Vec::new(),
            utf16_cursor: 0,
        };
        for child in &para.children {
            if let Some(ce) = child.as_element() {
                collect_rich_inline_elem(ce, 0, &state, &mut out);
            }
        }
        let para_plain: String = out.spans.iter().map(|s| s.text.as_str()).collect();
        plain_lines.push(para_plain);
        for m in out.mentions {
            record_mention_if_absent(&mut mentions, m);
        }
        rich_paragraphs.push(CommentRichParagraph {
            para_id: pid,
            list,
            spans: out.spans,
        });
    }

    (rich_paragraphs, mentions, last_para_id, plain_lines.join("\n"))
}

fn scan_comment_anchors_in_node(
    elem: &OoxmlElement,
    part_id: &PartId,
    visited: &mut usize,
    anchors: &mut BTreeMap<String, PartId>,
) {
    if *visited >= MAX_COMMENT_SCAN_VISITED {
        return;
    }
    *visited += 1;
    if matches!(
        elem.kind,
        NodeKind::CommentRangeStart | NodeKind::CommentRangeEnd | NodeKind::CommentReference
    ) && let Some(id) = elem.wml_attr("id")
    {
        anchors
            .entry(id.to_owned())
            .or_insert_with(|| part_id.clone());
    }
    for child in &elem.children {
        if let Some(child_elem) = child.as_element() {
            scan_comment_anchors_in_node(child_elem, part_id, visited, anchors);
            if *visited >= MAX_COMMENT_SCAN_VISITED {
                break;
            }
        }
    }
}

fn collect_comment_anchor_parts(
    pkg: &OoxmlPackage,
    comments_part_id: &PartId,
) -> BTreeMap<String, PartId> {
    let mut anchors = BTreeMap::new();
    let mut visited = 0usize;
    let comments_key = part_name_key(comments_part_id.as_str());
    for (part_idx, (part_id, part)) in pkg.parts().iter().enumerate() {
        if part_idx >= MAX_COMMENT_SCAN_PARTS || visited >= MAX_COMMENT_SCAN_VISITED {
            break;
        }
        if part_name_key(part_id.as_str()) == comments_key {
            continue;
        }
        scan_comment_anchors_in_node(&part.root, part_id, &mut visited, &mut anchors);
    }
    anchors
}

/// Lists all comments in `pkg` in authored order.
#[must_use]
pub fn list_comments(pkg: &OoxmlPackage) -> Vec<CommentSummary> {
    let Some(comments_part) = comments_part_of(pkg) else {
        return Vec::new();
    };
    let ext_map = read_comments_extended(pkg, &comments_part.part_id);
    let ids_map = read_comments_ids(pkg, &comments_part.part_id);
    let cex_map = read_comments_extensible(pkg, &comments_part.part_id);
    let hyperlink_map = resolve_comment_hyperlinks(pkg, &comments_part.part_id);
    let numbering = read_comment_numbering_defs(pkg);
    let anchor_parts = collect_comment_anchor_parts(pkg, &comments_part.part_id);
    let w16cid_ns = XmlNamespace::from_uri(W16CID_NS);

    let mut raw_comments = Vec::new();
    let mut id_by_para_id = BTreeMap::new();
    let mut id_by_durable_id = BTreeMap::new();

    for child in &comments_part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.kind != NodeKind::Comment {
            continue;
        }
        let Some(id) = elem.wml_attr("id") else {
            continue;
        };
        let (rich_paragraphs, mentions, last_para_id, text) =
            extract_comment_rich_body(elem, &hyperlink_map, &numbering);
        let durable_info = last_para_id.as_ref().and_then(|pid| ids_map.get(pid));
        let durable_id = durable_info.map(|(did, _)| did.clone());
        let ids_parent = durable_info.and_then(|(_, parent)| parent.clone());

        if let Some(ref pid) = last_para_id {
            id_by_para_id.insert(pid.clone(), id.to_owned());
        }
        if let Some(ref did) = durable_id {
            id_by_durable_id.insert(did.clone(), id.to_owned());
        }
        let direct_parent = elem
            .attr(&w16cid_ns, "parentId")
            .filter(|&p| p != id)
            .map(str::to_owned);

        raw_comments.push((
            elem,
            id.to_owned(),
            text,
            last_para_id,
            direct_parent,
            durable_id,
            ids_parent,
            rich_paragraphs,
            mentions,
        ));
    }

    raw_comments
        .into_iter()
        .map(
            |(
                elem,
                id,
                text,
                para_id,
                direct_parent,
                durable_id,
                ids_parent,
                rich_paragraphs,
                mut mentions,
            )| {
                let ext = para_id.as_ref().and_then(|pid| ext_map.get(pid));
                let cex = durable_id.as_ref().and_then(|did| cex_map.get(did));
                let parent_comment_id = direct_parent
                    .or_else(|| {
                        ext.and_then(|e| e.parent_para_id.as_ref())
                            .and_then(|ppid| id_by_para_id.get(ppid))
                            .filter(|&pid| pid != &id)
                            .cloned()
                    })
                    .or_else(|| {
                        ids_parent.as_ref().and_then(|pref| {
                            id_by_durable_id
                                .get(pref)
                                .or_else(|| id_by_para_id.get(pref))
                                .filter(|&pid| pid != &id)
                                .cloned()
                        })
                    });
                let (task, reactions) = if let Some(c) = cex {
                    for m in &c.mentions {
                        record_mention_if_absent(&mut mentions, m.clone());
                    }
                    (c.task.clone(), c.reactions.clone())
                } else {
                    (None, Vec::new())
                };
                CommentSummary {
                    anchored_part: anchor_parts.get(&id).cloned(),
                    id,
                    author: elem.wml_attr("author").unwrap_or("").to_owned(),
                    initials: elem.wml_attr("initials").map(str::to_owned),
                    date: elem.wml_attr("date").map(str::to_owned),
                    text,
                    para_id,
                    parent_comment_id,
                    done: ext.is_some_and(|e| e.done),
                    durable_id,
                    rich_paragraphs,
                    mentions,
                    task,
                    reactions,
                }
            },
        )
        .collect()
}

/// One projected UTF-16 span within a paragraph for a [`MarkupViewMode`] and [`MarkupFilter`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkupProjectedSpan {
    /// Start offset in UTF-16 code units within [`MarkupParagraphProjection::text`].
    pub utf16_start: usize,
    /// End offset in UTF-16 code units within [`MarkupParagraphProjection::text`].
    pub utf16_end: usize,
    /// Revision `w:id` when this span renders a tracked change in markup view.
    pub revision_id: Option<String>,
    /// Revision author when this span renders a tracked change in markup view.
    pub author: Option<String>,
    /// Revision kind when this span renders a tracked change in markup view.
    pub kind: Option<RevisionKind>,
    /// Active comment `w:id` values whose range encloses this span.
    pub comment_ids: Vec<String>,
}

/// Paragraph text and span attribution projected under a [`MarkupViewMode`] and [`MarkupFilter`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkupParagraphProjection {
    /// Projected paragraph text for the selected markup mode.
    pub text: String,
    /// UTF-16 spans annotating active revisions and comments inside `text`.
    pub spans: Vec<MarkupProjectedSpan>,
    /// `true` when the paragraph carries visible revision markup or a visible change bar signal.
    pub has_changes: bool,
}

fn is_revision_id_carrier(elem: &OoxmlElement) -> bool {
    elem.kind.is_content_revision_kind()
        || matches!(
            elem.kind,
            NodeKind::Comment
                | NodeKind::MoveFromRangeStart
                | NodeKind::MoveFromRangeEnd
                | NodeKind::MoveToRangeStart
                | NodeKind::MoveToRangeEnd
        )
        || is_property_revision_element(elem)
        || is_cell_or_numbering_revision(elem)
        || is_custom_xml_range_marker(elem)
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "ins" | "del" | "moveFrom" | "moveTo" | "comment"
            ))
}

/// Allocates the next non-negative unused revision identifier across all story parts and `comments.xml`.
pub fn allocate_next_revision_id(pkg: &OoxmlPackage) -> Result<i64, StoreError> {
    let mut max_id = 0i64;
    let mut stack = Vec::new();
    for (part_id, part) in pkg.parts() {
        if part_id.as_str().ends_with(".rels") {
            continue;
        }
        stack.push(part.root.as_ref());
        while let Some(elem) = stack.pop() {
            if is_revision_id_carrier(elem)
                && let Some(raw_id) = elem.wml_attr("id")
                && let Ok(parsed) = raw_id.trim().parse::<i64>()
                && parsed > max_id
            {
                max_id = parsed;
            }
            for child in &elem.children {
                if let Some(child_elem) = child.as_element() {
                    stack.push(child_elem.as_ref());
                }
            }
        }
    }
    max_id
        .checked_add(1)
        .ok_or_else(|| StoreError::InvalidArgs("revision ID overflow at i64::MAX".to_owned()))
}

fn record_para_id_attr(val: Option<&str>, used_hex: &mut BTreeSet<String>, max_small_id: &mut u32) {
    let Some(raw) = val else {
        return;
    };
    let upper = raw.trim().to_ascii_uppercase();
    if upper.len() == 8 && upper.bytes().all(|b| b.is_ascii_hexdigit()) {
        if let Ok(parsed) = u32::from_str_radix(&upper, 16)
            && parsed <= MAX_VALID_PARA_ID
            && parsed > *max_small_id
        {
            *max_small_id = parsed;
        }
        used_hex.insert(upper);
    }
}

/// Allocates a deterministic unused 8-character uppercase hexadecimal `w14:paraId`.
pub fn allocate_unique_para_id(pkg: &OoxmlPackage) -> Result<String, StoreError> {
    let mut used_hex = BTreeSet::new();
    let mut max_small_id = 0u32;
    let mut stack = Vec::new();

    for (part_id, part) in pkg.parts() {
        if part_id.as_str().ends_with(".rels") {
            continue;
        }
        stack.push(part.root.as_ref());
        while let Some(elem) = stack.pop() {
            record_para_id_attr(
                elem.attr(&XmlNamespace::W14, "paraId"),
                &mut used_hex,
                &mut max_small_id,
            );
            record_para_id_attr(
                elem.attr(&XmlNamespace::W15, "paraId"),
                &mut used_hex,
                &mut max_small_id,
            );
            record_para_id_attr(
                elem.attr(&XmlNamespace::W15, "paraIdParent"),
                &mut used_hex,
                &mut max_small_id,
            );
            for child in &elem.children {
                if let Some(child_elem) = child.as_element() {
                    stack.push(child_elem.as_ref());
                }
            }
        }
    }

    let start = if max_small_id < MAX_VALID_PARA_ID {
        max_small_id + 1
    } else {
        1
    };
    for candidate in (start..=MAX_VALID_PARA_ID).chain(1..start) {
        let formatted = format!("{candidate:08X}");
        if !used_hex.contains(&formatted) {
            return Ok(formatted);
        }
    }
    Err(StoreError::InvalidArgs(
        "no available 8-hex w14:paraId values remain".to_owned(),
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActiveRevisionMark {
    revision_id: Option<String>,
    author: Option<String>,
    kind: RevisionKind,
}

struct ProjectionState<'a> {
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
    text: String,
    utf16_cursor: usize,
    spans: Vec<MarkupProjectedSpan>,
    has_changes: bool,
    active_comments: Vec<String>,
}

impl<'a> ProjectionState<'a> {
    fn new(mode: MarkupViewMode, filter: &'a MarkupFilter) -> Self {
        Self {
            mode,
            filter,
            text: String::new(),
            utf16_cursor: 0,
            spans: Vec::new(),
            has_changes: false,
            active_comments: Vec::new(),
        }
    }

    fn current_comment_ids(&self) -> Vec<String> {
        if self.filter.show_comments {
            self.active_comments.clone()
        } else {
            Vec::new()
        }
    }

    fn push_text(&mut self, segment: &str, active_rev: Option<&ActiveRevisionMark>) {
        let utf16_len = segment.encode_utf16().count();
        if utf16_len == 0 {
            return;
        }
        let start = self.utf16_cursor;
        let end = start.saturating_add(utf16_len);
        self.utf16_cursor = end;
        self.text.push_str(segment);

        let (revision_id, author, kind) = if let Some(rev) = active_rev {
            (rev.revision_id.clone(), rev.author.clone(), Some(rev.kind))
        } else {
            (None, None, None)
        };
        let comment_ids = self.current_comment_ids();
        if let Some(prev) = self.spans.last_mut()
            && prev.utf16_end == start
            && prev.revision_id == revision_id
            && prev.author == author
            && prev.kind == kind
            && prev.comment_ids == comment_ids
        {
            prev.utf16_end = end;
        } else {
            self.spans.push(MarkupProjectedSpan {
                utf16_start: start,
                utf16_end: end,
                revision_id,
                author,
                kind,
                comment_ids,
            });
        }
    }

    fn push_char(&mut self, ch: char, active_rev: Option<&ActiveRevisionMark>) {
        let mut buf = [0u8; 4];
        let encoded = ch.encode_utf8(&mut buf);
        self.push_text(encoded, active_rev);
    }

    fn handle_comment_marker(&mut self, elem: &OoxmlElement) {
        if !self.filter.show_comments {
            return;
        }
        let Some(id) = elem.wml_attr("id") else {
            return;
        };
        if elem.kind == NodeKind::CommentRangeStart
            || (elem.kind == NodeKind::Generic && elem.is_wml("commentRangeStart"))
        {
            if !self.active_comments.iter().any(|existing| existing == id) {
                self.active_comments.push(id.to_owned());
            }
        } else if (elem.kind == NodeKind::CommentRangeEnd
            || (elem.kind == NodeKind::Generic && elem.is_wml("commentRangeEnd")))
            && let Some(pos) = self
                .active_comments
                .iter()
                .position(|existing| existing == id)
        {
            self.active_comments.remove(pos);
        }
    }
}

fn collect_comment_markers_only(
    elem: &OoxmlElement,
    depth: usize,
    state: &mut ProjectionState<'_>,
) {
    if !state.filter.show_comments || depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
        return;
    }
    state.handle_comment_marker(elem);
    for child in &elem.children {
        if let Some(child_elem) = child.as_element() {
            collect_comment_markers_only(child_elem, depth + 1, state);
        }
    }
}

fn elem_is_ins(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::RevisionInsert || (elem.kind == NodeKind::Generic && elem.is_wml("ins"))
}

fn elem_is_move_to(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::RevisionMoveTo
        || (elem.kind == NodeKind::Generic && elem.is_wml("moveTo"))
}

fn elem_is_del(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::RevisionDelete || (elem.kind == NodeKind::Generic && elem.is_wml("del"))
}

fn elem_is_move_from(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::RevisionMoveFrom
        || (elem.kind == NodeKind::Generic && elem.is_wml("moveFrom"))
}

fn rev_author_visible(elem: &OoxmlElement, filter: &MarkupFilter) -> bool {
    let author = elem.wml_attr("author").unwrap_or("");
    filter.is_author_visible(author)
}

fn rev_mark_for_elem(elem: &OoxmlElement, kind: RevisionKind) -> ActiveRevisionMark {
    ActiveRevisionMark {
        revision_id: elem.wml_attr("id").map(str::to_owned),
        author: elem.wml_attr("author").map(str::to_owned),
        kind,
    }
}

fn find_visible_rpr_change<'a>(
    run: &'a OoxmlElement,
    filter: &MarkupFilter,
) -> Option<&'a OoxmlElement> {
    if !filter.show_formatting {
        return None;
    }
    let rpr = run
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::RunProperties || c.is_wml("rPr"))?;
    rpr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("rPrChange") && rev_author_visible(c, filter))
        .map(Arc::as_ref)
}

fn direct_visible_revision_match(
    elem: &OoxmlElement,
    inside_props: bool,
    filter: &MarkupFilter,
) -> Option<bool> {
    if elem_is_del(elem) || elem_is_move_from(elem) {
        return Some(filter.show_insertions_deletions && rev_author_visible(elem, filter));
    }
    if elem_is_ins(elem) || elem_is_move_to(elem) {
        return (filter.show_insertions_deletions && rev_author_visible(elem, filter))
            .then_some(true);
    }
    if elem.namespace == XmlNamespace::Wml
        && (matches!(
            elem.local_name.as_ref(),
            "cellIns" | "cellDel" | "cellMerge"
        ) || is_custom_xml_range_start(elem))
    {
        return Some(filter.show_insertions_deletions && rev_author_visible(elem, filter));
    }
    if is_property_revision_element(elem)
        || (elem.namespace == XmlNamespace::Wml && elem.local_name.as_ref() == "numberingChange")
    {
        return Some(filter.show_formatting && rev_author_visible(elem, filter));
    }
    if (elem.kind == NodeKind::DeletedText
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(elem.local_name.as_ref(), "delText" | "delInstrText")))
        && filter.show_insertions_deletions
        && !inside_props
    {
        return Some(true);
    }
    None
}

fn scan_visible_changes_in_tree(
    elem: &OoxmlElement,
    inside_props: bool,
    depth: usize,
    filter: &MarkupFilter,
) -> bool {
    if depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
        return false;
    }
    if let Some(matched) = direct_visible_revision_match(elem, inside_props, filter) {
        return matched;
    }

    let next_in_props = inside_props || is_property_container(elem);
    elem.children.iter().any(|child| {
        child
            .as_element()
            .is_some_and(|e| scan_visible_changes_in_tree(e, next_in_props, depth + 1, filter))
    })
}

fn emit_leaf_element(
    elem: &OoxmlElement,
    allow_del_text: bool,
    active_rev: Option<&ActiveRevisionMark>,
    state: &mut ProjectionState<'_>,
) -> bool {
    if elem.kind == NodeKind::Text || (allow_del_text && elem.kind == NodeKind::DeletedText) {
        for child in &elem.children {
            if let Some(t) = child.as_text() {
                state.push_text(&t.value, active_rev);
            }
        }
        return true;
    }
    if elem.kind == NodeKind::Generic {
        if elem.is_wml("t") || (allow_del_text && elem.is_wml("delText")) {
            for child in &elem.children {
                if let Some(t) = child.as_text() {
                    state.push_text(&t.value, active_rev);
                }
            }
            return true;
        }
        if elem.is_wml("noBreakHyphen") {
            state.push_char('\u{2011}', active_rev);
            return true;
        }
        if elem.is_wml("softHyphen") {
            state.push_char('\u{00AD}', active_rev);
            return true;
        }
        if elem.is_wml("sym") {
            state.push_char('(', active_rev);
            return true;
        }
        if elem.is_wml("ruby") {
            state.push_char('\u{FFFC}', active_rev);
            return true;
        }
        return false;
    }
    match elem.kind {
        NodeKind::Tab => {
            state.push_char('\t', active_rev);
            true
        }
        NodeKind::HardBreak => {
            let ch = if elem.local_name.as_ref() != "cr" && elem.wml_attr("type") == Some("page") {
                '\u{000C}'
            } else {
                '\n'
            };
            state.push_char(ch, active_rev);
            true
        }
        NodeKind::Drawing | NodeKind::EmbeddedObject | NodeKind::NoteReference | NodeKind::Ruby => {
            state.push_char('\u{FFFC}', active_rev);
            true
        }
        _ => false,
    }
}

fn should_suppress_skipped_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::InstrText
            | NodeKind::FldChar
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
            | NodeKind::MoveFromRangeStart
            | NodeKind::MoveFromRangeEnd
            | NodeKind::MoveToRangeStart
            | NodeKind::MoveToRangeEnd
            | NodeKind::CommentRangeStart
            | NodeKind::CommentRangeEnd
    ) || is_custom_xml_range_marker(elem)
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "delInstrText" | "instrText" | "fldChar"
            ))
}

fn project_inline_children(
    children: &[OoxmlNode],
    depth: usize,
    active_rev: Option<&ActiveRevisionMark>,
    allow_del_text: bool,
    state: &mut ProjectionState<'_>,
) {
    for child in children {
        if let Some(elem) = child.as_element() {
            project_inline_elem(elem, depth + 1, active_rev, allow_del_text, state);
        }
    }
}

fn project_revision_wrapper(
    elem: &OoxmlElement,
    depth: usize,
    active_rev: Option<&ActiveRevisionMark>,
    allow_del_text: bool,
    state: &mut ProjectionState<'_>,
) {
    let is_ins_like = elem_is_ins(elem) || elem_is_move_to(elem);
    let kind = if elem_is_ins(elem) {
        RevisionKind::Insertion
    } else if elem_is_move_to(elem) {
        RevisionKind::MoveTo
    } else if elem_is_del(elem) {
        RevisionKind::Deletion
    } else {
        RevisionKind::MoveFrom
    };

    match state.mode {
        MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => {
            if is_ins_like {
                project_inline_children(&elem.children, depth, None, false, state);
            } else {
                collect_comment_markers_only(elem, depth, state);
            }
        }
        MarkupViewMode::Original => {
            if is_ins_like {
                collect_comment_markers_only(elem, depth, state);
            } else {
                project_inline_children(&elem.children, depth, None, true, state);
            }
        }
        MarkupViewMode::AllMarkup => {
            let visible =
                state.filter.show_insertions_deletions && rev_author_visible(elem, state.filter);
            if is_ins_like {
                let mark = if visible {
                    state.has_changes = true;
                    Some(rev_mark_for_elem(elem, kind))
                } else {
                    None
                };
                let effective = mark.as_ref().or(active_rev);
                project_inline_children(&elem.children, depth, effective, allow_del_text, state);
            } else if visible {
                state.has_changes = true;
                let mark = rev_mark_for_elem(elem, kind);
                project_inline_children(&elem.children, depth, Some(&mark), true, state);
            } else {
                collect_comment_markers_only(elem, depth, state);
            }
        }
    }
}

fn project_inline_elem(
    elem: &OoxmlElement,
    depth: usize,
    active_rev: Option<&ActiveRevisionMark>,
    allow_del_text: bool,
    state: &mut ProjectionState<'_>,
) {
    if depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
        return;
    }
    state.handle_comment_marker(elem);

    if elem_is_ins(elem) || elem_is_move_to(elem) || elem_is_del(elem) || elem_is_move_from(elem) {
        project_revision_wrapper(elem, depth, active_rev, allow_del_text, state);
        return;
    }
    if should_suppress_skipped_elem(elem) {
        if state.mode == MarkupViewMode::AllMarkup
            && ((is_custom_xml_range_start(elem)
                && state.filter.show_insertions_deletions
                && rev_author_visible(elem, state.filter))
                || (elem.kind == NodeKind::Generic
                    && elem.is_wml("delInstrText")
                    && state.filter.show_insertions_deletions))
        {
            state.has_changes = true;
        }
        collect_comment_markers_only(elem, depth, state);
        return;
    }
    if elem.kind == NodeKind::DeletedText
        || (elem.kind == NodeKind::Generic && elem.is_wml("delText"))
    {
        if allow_del_text {
            let _ = emit_leaf_element(elem, true, active_rev, state);
        }
        return;
    }
    if emit_leaf_element(elem, allow_del_text, active_rev, state) {
        return;
    }

    if elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r")) {
        let fmt_mark = if state.mode == MarkupViewMode::AllMarkup {
            if let Some(chg) = find_visible_rpr_change(elem, state.filter) {
                state.has_changes = true;
                active_rev
                    .is_none()
                    .then(|| rev_mark_for_elem(chg, RevisionKind::FormatChange))
            } else {
                None
            }
        } else {
            None
        };
        let effective = fmt_mark.as_ref().or(active_rev);
        project_inline_children(&elem.children, depth, effective, allow_del_text, state);
        return;
    }

    if elem.kind == NodeKind::ContentControl {
        if let Some(content) = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| {
                c.kind == NodeKind::ContentControlContent
                    || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
            })
        {
            project_inline_children(&content.children, depth, active_rev, allow_del_text, state);
        }
        return;
    }

    if matches!(elem.kind, NodeKind::Hyperlink | NodeKind::FldSimple)
        || is_transparent_generic_inline(elem)
    {
        project_inline_children(&elem.children, depth, active_rev, allow_del_text, state);
    }
}

/// Projects `paragraph` text and revision/comment spans for `mode` and `filter`.
#[must_use]
pub fn project_paragraph_for_markup_mode(
    paragraph: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> MarkupParagraphProjection {
    let mut state = ProjectionState::new(mode, filter);
    for child in &paragraph.children {
        if let Some(elem) = child.as_element() {
            if mode == MarkupViewMode::AllMarkup
                && (elem.kind == NodeKind::ParagraphProperties || elem.is_wml("pPr"))
                && scan_visible_changes_in_tree(elem, true, 0, filter)
            {
                state.has_changes = true;
            }
            project_inline_elem(elem, 0, None, false, &mut state);
        }
    }
    let has_changes = match mode {
        MarkupViewMode::NoMarkup | MarkupViewMode::Original => false,
        MarkupViewMode::AllMarkup => state.has_changes,
        MarkupViewMode::SimpleMarkup => paragraph
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| scan_visible_changes_in_tree(e, false, 0, filter)),
    };
    MarkupParagraphProjection {
        text: state.text,
        spans: state.spans,
        has_changes,
    }
}

/// Projected visibility and revision metadata for a table cell `<w:tc>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableCellMarkupProjection {
    /// Whether the cell should be rendered in the active markup mode.
    pub include_cell: bool,
    /// Active structural cell revision kind when rendered in `AllMarkup`.
    pub revision_kind: Option<RevisionKind>,
    /// Author associated with `revision_kind`.
    pub revision_author: Option<String>,
    /// Whether `w:delText` inside paragraphs of this cell should be shown.
    pub allow_del_text: bool,
    /// Author for change-bar emission when visible in `AllMarkup` or `SimpleMarkup`.
    pub change_bar_author: Option<String>,
    /// Whether `Original` mode restores `w:vMergeOrig` from `w:cellMerge`.
    pub use_vmerge_orig: bool,
    /// Original vertical-merge attribute (`Some("rest")`, `Some("cont")`, or `None`).
    pub vmerge_orig: Option<String>,
}

fn find_tc_pr_child<'a>(tc_pr: Option<&'a OoxmlElement>, name: &str) -> Option<&'a OoxmlElement> {
    tc_pr?
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml(name))
        .map(Arc::as_ref)
}

fn cell_author_owned(elem: &OoxmlElement) -> String {
    elem.wml_attr("author").unwrap_or("").to_owned()
}

fn project_cell_all_markup(
    cell_del: Option<&OoxmlElement>,
    cell_ins: Option<&OoxmlElement>,
    cell_merge: Option<&OoxmlElement>,
    filter: &MarkupFilter,
) -> TableCellMarkupProjection {
    if let Some(del_el) = cell_del {
        if !filter.show_insertions_deletions || !rev_author_visible(del_el, filter) {
            return TableCellMarkupProjection {
                include_cell: false,
                revision_kind: None,
                revision_author: None,
                allow_del_text: false,
                change_bar_author: None,
                use_vmerge_orig: false,
                vmerge_orig: None,
            };
        }
        let author = cell_author_owned(del_el);
        return TableCellMarkupProjection {
            include_cell: true,
            revision_kind: Some(RevisionKind::TableCellDelete),
            revision_author: (!author.is_empty()).then(|| author.clone()),
            allow_del_text: true,
            change_bar_author: Some(author),
            use_vmerge_orig: false,
            vmerge_orig: None,
        };
    }
    let active = cell_ins
        .map(|el| (RevisionKind::TableCellInsert, el))
        .or_else(|| cell_merge.map(|el| (RevisionKind::TableCellMerge, el)));
    if let Some((kind, el)) = active
        && filter.show_insertions_deletions
        && rev_author_visible(el, filter)
    {
        let author = cell_author_owned(el);
        return TableCellMarkupProjection {
            include_cell: true,
            revision_kind: Some(kind),
            revision_author: (!author.is_empty()).then(|| author.clone()),
            allow_del_text: false,
            change_bar_author: Some(author),
            use_vmerge_orig: false,
            vmerge_orig: None,
        };
    }
    TableCellMarkupProjection {
        include_cell: true,
        revision_kind: None,
        revision_author: None,
        allow_del_text: false,
        change_bar_author: None,
        use_vmerge_orig: false,
        vmerge_orig: None,
    }
}

/// Projects structural table-cell revision state (`w:cellIns`, `w:cellDel`, `w:cellMerge`)
/// for `mode` and `filter`.
#[must_use]
pub fn project_table_cell_for_markup_mode(
    tc_pr: Option<&OoxmlElement>,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> TableCellMarkupProjection {
    let cell_del = find_tc_pr_child(tc_pr, "cellDel");
    let cell_ins = find_tc_pr_child(tc_pr, "cellIns");
    let cell_merge = find_tc_pr_child(tc_pr, "cellMerge");
    match mode {
        MarkupViewMode::NoMarkup => TableCellMarkupProjection {
            include_cell: cell_del.is_none(),
            revision_kind: None,
            revision_author: None,
            allow_del_text: false,
            change_bar_author: None,
            use_vmerge_orig: false,
            vmerge_orig: None,
        },
        MarkupViewMode::Original => TableCellMarkupProjection {
            include_cell: cell_ins.is_none(),
            revision_kind: None,
            revision_author: None,
            allow_del_text: cell_del.is_some(),
            change_bar_author: None,
            use_vmerge_orig: cell_merge.is_some(),
            vmerge_orig: cell_merge.and_then(|el| {
                el.wml_attr("vMergeOrig")
                    .or_else(|| el.attr(&XmlNamespace::None, "vMergeOrig"))
                    .map(str::to_owned)
            }),
        },
        MarkupViewMode::SimpleMarkup => {
            let change_bar_author = [cell_del, cell_ins, cell_merge]
                .into_iter()
                .flatten()
                .find(|el| filter.show_insertions_deletions && rev_author_visible(el, filter))
                .map(cell_author_owned);
            TableCellMarkupProjection {
                include_cell: cell_del.is_none(),
                revision_kind: None,
                revision_author: None,
                allow_del_text: false,
                change_bar_author,
                use_vmerge_orig: false,
                vmerge_orig: None,
            }
        }
        MarkupViewMode::AllMarkup => project_cell_all_markup(cell_del, cell_ins, cell_merge, filter),
    }
}

#[cfg(test)]
mod tests;
