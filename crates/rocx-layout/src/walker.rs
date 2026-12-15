//! Story container walker, SDT/form-field metadata extraction, and final-markup
//! paragraph inline projection aligned with `rocx_store::project_final_paragraph_text`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{
    AuthorColorIndex, FormValidationRule, HalfPoints, MarkupFilter, MarkupViewMode, NodeId,
    PartId, RevisionDecoration, RevisionKind, RubyAlign, sanitize_hyperlink_url,
};
use rocx_fonts::{detect_symbol_encoding, remap_symbol_char};
use rocx_store::{
    ContentControlLock, MceContext, MceScope, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    REL_TYPE_HYPERLINK, REL_TYPE_SUBDOCUMENT, SdtFormProps, TargetMode, XmlNamespace,
    is_form_eligible_sdt, parse_sdt_form_props, validate_form_field_value,
};

use crate::cascade::{
    ResolvedParagraphStyle, ResolvedRunStyle, StyleCascade, TabStopAlignment, TabStopLeader,
    effective_p_pr_for_mode, last_wml_child,
};
use crate::model::SdtControlBox;

const MAX_WALK_DEPTH: usize = 64;
const MAX_INLINE_DEPTH: usize = 32;
const MAX_MARKUP_SCAN_PARTS: usize = 512;
const MAX_MARKUP_SCAN_NODES: usize = 200_000;
const MAX_MARKUP_AUTHORS: usize = 10_000;
const MAX_OPEN_COMMENTS: usize = 1024;

/// Document-wide catalog of deterministic author palette assignments and comment authors.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MarkupCatalog {
    /// Sorted unique author names mapped to deterministic 0..8 palette indices.
    pub author_colors: BTreeMap<String, AuthorColorIndex>,
    /// Comment id (`w:id`) to author name mapping extracted from `comments.xml`.
    pub comment_authors: BTreeMap<String, String>,
    /// Deterministic 64-bit digest over `author_colors` and `comment_authors`.
    pub digest: u64,
}

impl MarkupCatalog {
    /// Collects deterministic author palette slots and comment authorship from `pkg`.
    ///
    /// Returns an empty zero-allocation catalog in `NoMarkup` and `Original` modes.
    #[must_use]
    pub fn from_package_for_mode(pkg: &OoxmlPackage, mode: MarkupViewMode) -> Self {
        if !matches!(
            mode,
            MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
        ) {
            return Self::default();
        }
        let mut authors = BTreeSet::new();
        let mut comment_authors = BTreeMap::new();
        let mut visited_nodes = 0usize;

        for (part_id, part) in pkg.parts().iter().take(MAX_MARKUP_SCAN_PARTS) {
            if part_id.as_str().ends_with(".rels") {
                continue;
            }
            scan_part_for_markup(
                &part.root,
                &mut visited_nodes,
                &mut authors,
                &mut comment_authors,
            );
            if visited_nodes >= MAX_MARKUP_SCAN_NODES {
                break;
            }
        }

        let mut author_colors = BTreeMap::new();
        for (idx, author) in authors.into_iter().enumerate() {
            author_colors.insert(author, AuthorColorIndex::from_ordinal(idx));
        }
        let digest = compute_markup_catalog_digest(&author_colors, &comment_authors);
        Self {
            author_colors,
            comment_authors,
            digest,
        }
    }

    /// Returns the deterministic palette color index for `author`.
    #[must_use]
    pub fn color_for_author(&self, author: &str) -> AuthorColorIndex {
        self.author_colors
            .get(author)
            .copied()
            .unwrap_or(AuthorColorIndex(0))
    }

    /// Returns the author palette index associated with `comment_id`.
    #[must_use]
    pub fn color_for_comment(&self, comment_id: &str) -> AuthorColorIndex {
        let author = self
            .comment_authors
            .get(comment_id)
            .map_or("", String::as_str);
        self.color_for_author(author)
    }

    fn is_comment_visible(&self, comment_id: &str, filter: &MarkupFilter) -> bool {
        let author = self
            .comment_authors
            .get(comment_id)
            .map_or("", String::as_str);
        filter.is_author_visible(author)
    }
}

fn scan_part_for_markup(
    root: &OoxmlElement,
    visited_nodes: &mut usize,
    authors: &mut BTreeSet<String>,
    comment_authors: &mut BTreeMap<String, String>,
) {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if *visited_nodes >= MAX_MARKUP_SCAN_NODES {
            break;
        }
        *visited_nodes += 1;
        record_elem_markup_metadata(elem, authors, comment_authors);
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
}

fn record_elem_markup_metadata(
    elem: &OoxmlElement,
    authors: &mut BTreeSet<String>,
    comment_authors: &mut BTreeMap<String, String>,
) {
    let is_comment = elem.kind == NodeKind::Comment
        || (elem.namespace == XmlNamespace::Wml && elem.local_name.as_ref() == "comment");
    if is_comment {
        let author = elem_author_opt(elem);
        if let Some(a) = author
            && authors.len() < MAX_MARKUP_AUTHORS
        {
            authors.insert(a.to_owned());
        }
        if let Some(id) = elem_wml_id_opt(elem)
            && comment_authors.len() < MAX_MARKUP_AUTHORS
        {
            comment_authors.insert(id.to_owned(), author.unwrap_or("").to_owned());
        }
        return;
    }
    if is_revision_author_elem(elem)
        && let Some(a) = elem_author_opt(elem)
        && authors.len() < MAX_MARKUP_AUTHORS
    {
        authors.insert(a.to_owned());
    }
}

fn is_revision_author_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionInsert
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::RevisionMoveTo
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "ins"
                | "del"
                | "moveFrom"
                | "moveTo"
                | "rPrChange"
                | "pPrChange"
                | "tblPrChange"
                | "tblPrExChange"
                | "trPrChange"
                | "tcPrChange"
                | "sectPrChange"
                | "tblGridChange"
                | "numberingChange"
                | "cellIns"
                | "cellDel"
                | "cellMerge"
                | "customXmlInsRangeStart"
                | "customXmlDelRangeStart"
                | "customXmlMoveFromRangeStart"
                | "customXmlMoveToRangeStart"
        ))
}

fn compute_markup_catalog_digest(
    author_colors: &BTreeMap<String, AuthorColorIndex>,
    comment_authors: &BTreeMap<String, String>,
) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |hash: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *hash ^= u64::from(b);
            *hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    mix(&mut h, &(author_colors.len() as u64).to_le_bytes());
    for (author, color) in author_colors {
        mix(&mut h, &(author.len() as u64).to_le_bytes());
        mix(&mut h, author.as_bytes());
        mix(&mut h, &[color.0]);
    }
    mix(&mut h, &(comment_authors.len() as u64).to_le_bytes());
    for (id, author) in comment_authors {
        mix(&mut h, &(id.len() as u64).to_le_bytes());
        mix(&mut h, id.as_bytes());
        mix(&mut h, &(author.len() as u64).to_le_bytes());
        mix(&mut h, author.as_bytes());
    }
    h
}

/// Markup parameters passed into [`walk_paragraph_inlines_for_mode`].
#[derive(Debug, Clone, Copy)]
pub struct MarkupWalkOptions<'a> {
    /// Active markup display mode.
    pub mode: MarkupViewMode,
    /// Author and category visibility filter.
    pub filter: &'a MarkupFilter,
    /// Optional document-wide author palette and comment lookup.
    pub catalog: Option<&'a MarkupCatalog>,
    /// Block-level revision wrapper enclosing this paragraph, if any.
    pub enclosing_block_rev: Option<(RevisionKind, Option<&'a str>)>,
    /// Whether this paragraph sits inside an accepted-deleted block (`Original`/`AllMarkup`).
    pub block_allow_del_text: bool,
}

impl<'a> MarkupWalkOptions<'a> {
    /// Constructs default `NoMarkup` options with no overhead.
    #[must_use]
    pub fn no_markup(filter: &'a MarkupFilter) -> Self {
        Self {
            mode: MarkupViewMode::NoMarkup,
            filter,
            catalog: None,
            enclosing_block_rev: None,
            block_allow_del_text: false,
        }
    }
}

/// Comment highlight span resolved in paragraph UTF-16 coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParaCommentSpan {
    /// Comment id (`w:id`).
    pub comment_id: String,
    /// Inclusive UTF-16 start offset in this paragraph's active projection.
    pub utf16_start: u32,
    /// Exclusive UTF-16 end offset in this paragraph's active projection.
    pub utf16_end: u32,
    /// Author palette color index.
    pub author_color: AuthorColorIndex,
    /// True if this paragraph owns the initial `<w:commentRangeStart>` or `<w:commentReference>`.
    pub is_start_paragraph: bool,
}

/// Tracked-change UTF-16 marker inside a paragraph used to place `LineBox` margin change bars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParaChangeMarker {
    /// Inclusive UTF-16 start offset (equals `utf16_end` for collapsed deletions in `SimpleMarkup`).
    pub utf16_start: u32,
    /// Exclusive UTF-16 end offset.
    pub utf16_end: u32,
    /// Author palette color index.
    pub author_color: AuthorColorIndex,
}

/// Story block yielded by walking `w:body`, headers/footers, table cells, or notes.
#[derive(Debug, Clone)]
pub enum StoryBlock {
    /// Paragraph block (`w:p`).
    Paragraph(StoryParagraph),
    /// Table block (`w:tbl`, laid out by Task 6).
    Table(StoryTable),
    /// Master-document subdocument reference (`w:subDoc`).
    SubDocument {
        /// Canonical `<w:subDoc>` element `NodeId`.
        node_id: NodeId,
        /// Authored relationship ID (`r:id`).
        rel_id: String,
        /// Verbatim `External` relationship target path (populated when package is supplied).
        target_path: String,
    },
}

/// Walked paragraph node with owning part, properties, and optional section break.
#[derive(Debug, Clone)]
pub struct StoryParagraph {
    /// Owning OPC part.
    pub part_id: PartId,
    /// Canonical `<w:p>` element.
    pub element: Arc<OoxmlElement>,
    /// Optional `<w:pPr>` element.
    pub p_pr: Option<Arc<OoxmlElement>>,
    /// Optional `<w:pPr>/<w:sectPr>` closing a section after this paragraph.
    pub sect_pr: Option<Arc<OoxmlElement>>,
    /// Any block-level SDT metadata enclosing this paragraph.
    pub enclosing_sdts: Vec<SdtMetadata>,
    /// Enclosing block-level revision (`w:ins`/`w:del`/`w:moveFrom`/`w:moveTo`) when active.
    pub enclosing_block_rev: Option<(RevisionKind, Option<String>)>,
    /// True when nested inside a visible block-level deletion/moveFrom wrapper.
    pub block_allow_del_text: bool,
    /// Block-level `<w:bookmarkStart>` `(id, name)` markers immediately preceding this paragraph.
    pub leading_block_bookmarks: Vec<(String, String)>,
    /// Block-level `<w:bookmarkEnd>` `id` markers closing at this paragraph.
    pub trailing_block_bookmark_ends: Vec<String>,
    /// Active MCE namespace/`Ignorable`/`ProcessContent` scope at this paragraph.
    pub mce_scope: MceScope,
}

/// Walked table node.
#[derive(Debug, Clone)]
pub struct StoryTable {
    /// Owning OPC part.
    pub part_id: PartId,
    /// Canonical `<w:tbl>` element.
    pub element: Arc<OoxmlElement>,
    /// Enclosing block-level revision (`w:ins`/`w:del`/`w:moveFrom`/`w:moveTo`) when active.
    pub enclosing_block_rev: Option<(RevisionKind, Option<String>)>,
    /// True when nested inside a visible block-level deletion/moveFrom wrapper.
    pub block_allow_del_text: bool,
    /// Active MCE namespace/`Ignorable`/`ProcessContent` scope at this table.
    pub mce_scope: MceScope,
}

/// SDT classification exposed by [`walk_story_blocks`] and inline walkers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SdtKind {
    PlainText,
    RichText,
    Checkbox {
        checked: bool,
        glyph: char,
    },
    Date {
        full_date: Option<String>,
        format: Option<String>,
    },
    Dropdown {
        combo_box: bool,
        display_text: Option<String>,
        items: Vec<(String, String)>,
    },
    Picture,
    Group,
    Equation,
    Citation,
    Bibliography,
    DocPartObj,
    DocPartList,
    RepeatingSection,
    RepeatingSectionItem,
}

/// Extracted SDT properties from `<w:sdtPr>`.
#[derive(Debug, Clone, PartialEq)]
pub struct SdtMetadata {
    pub node_id: NodeId,
    pub alias: Option<Arc<str>>,
    pub tag: Option<Arc<str>>,
    pub showing_placeholder: bool,
    pub kind: SdtKind,
    pub form_props: SdtFormProps,
    pub is_form_eligible: bool,
    pub block_full_text: Option<String>,
    pub block_has_picture: bool,
}

/// Legacy Word form-field data extracted from `<w:fldChar>/<w:ffData>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyFormKind {
    CheckBox { checked: bool },
    DropDown { selected: Option<String> },
    TextInput { default_text: String },
}

/// Extracted `<w:ffData>` descriptor attached to a `begin` field delimiter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyFormField {
    pub fld_char_id: NodeId,
    pub name: Option<Arc<str>>,
    pub enabled: bool,
    pub kind: LegacyFormKind,
}

/// Break kind inside a paragraph run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineBreakKind {
    Line,
    Page,
    Column,
}

/// Field delimiter type (`w:fldChar/@w:fldCharType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FldCharKind {
    Begin,
    Separate,
    End,
}

/// Explicit BiDi wrapper directive from `w:dir` or `w:bdo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BidiOverrideDir {
    Ltr,
    Rtl,
}

/// Parsed `<w:ptab>` positional tab specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionalTabSpec {
    pub alignment: TabStopAlignment,
    pub relative_to_indent: bool,
    pub leader: TabStopLeader,
}

impl PositionalTabSpec {
    fn from_wml_elem(ce: &OoxmlElement) -> Self {
        let alignment = ce
            .wml_attr("alignment")
            .and_then(TabStopAlignment::from_wml)
            .unwrap_or(TabStopAlignment::Left);
        let relative_to_indent = ce.wml_attr("relativeTo") == Some("indent");
        let leader = ce
            .wml_attr("leader")
            .map_or(TabStopLeader::None, TabStopLeader::from_wml);
        Self {
            alignment,
            relative_to_indent,
            leader,
        }
    }
}

/// Single run segment inside `<w:rt>` or `<w:rubyBase>`.
#[derive(Debug, Clone)]
pub struct RubyRunPart {
    pub text: String,
    pub style: ResolvedRunStyle,
    pub revision_decoration: Option<RevisionDecoration>,
}

/// Extracted phonetic guide properties and runs from `<w:ruby>`.
#[derive(Debug, Clone)]
pub struct RubyWalkData {
    pub align: RubyAlign,
    pub hps_pt: Option<f32>,
    pub hps_raise_pt: Option<f32>,
    pub hps_base_pt: Option<f32>,
    pub lid: Option<Arc<str>>,
    pub rt_runs: Vec<RubyRunPart>,
    pub base_runs: Vec<RubyRunPart>,
}

/// Single projected inline token inside a paragraph in logical order.
#[derive(Debug, Clone)]
pub enum InlineToken {
    Text {
        node_id: NodeId,
        text: String,
        utf16_start: u32,
        utf16_len: u32,
        style: ResolvedRunStyle,
        hyperlink: Option<Arc<str>>,
        vanish: bool,
        bidi_dir: Option<BidiOverrideDir>,
        revision_decoration: Option<RevisionDecoration>,
    },
    Tab {
        node_id: NodeId,
        utf16_start: u32,
        style: ResolvedRunStyle,
        hyperlink: Option<Arc<str>>,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    },
    PositionalTab {
        node_id: NodeId,
        utf16_start: u32,
        spec: PositionalTabSpec,
        style: ResolvedRunStyle,
        hyperlink: Option<Arc<str>>,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    },
    Break {
        node_id: NodeId,
        kind: InlineBreakKind,
        utf16_start: u32,
        style: ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    },
    SoftHyphen {
        node_id: NodeId,
        utf16_start: u32,
        style: ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    },
    Drawing {
        node_id: NodeId,
        element: Arc<OoxmlElement>,
        is_anchored: bool,
        utf16_start: u32,
        style: ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    },
    Math {
        node_id: NodeId,
        element: Arc<OoxmlElement>,
        is_display: bool,
        utf16_start: u32,
        style: ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    },
    /// Inert OLE embedded object (`<w:object>`).
    EmbeddedObject {
        node_id: NodeId,
        element: Arc<OoxmlElement>,
        utf16_start: u32,
        style: ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    },
    /// East Asian phonetic guide (`<w:ruby>`).
    Ruby {
        node_id: NodeId,
        data: Arc<RubyWalkData>,
        utf16_start: u32,
        style: ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    },
    NoteReference {
        node_id: NodeId,
        note_id: i32,
        is_footnote: bool,
        custom_mark_follows: bool,
        is_note_ref_marker: bool,
        utf16_start: u32,
        utf16_len: u32,
        style: ResolvedRunStyle,
        hyperlink: Option<Arc<str>>,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    },
    NoteSeparator {
        node_id: NodeId,
        is_continuation: bool,
        utf16_start: u32,
        style: ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    },
    Symbol {
        node_id: NodeId,
        glyph_char: char,
        font_family: Option<Arc<str>>,
        utf16_start: u32,
        style: ResolvedRunStyle,
        hyperlink: Option<Arc<str>>,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    },
    FldSimple {
        node_id: NodeId,
        instr: String,
        cached_tokens: Vec<InlineToken>,
        utf16_start: u32,
        cached_utf16_len: u32,
        style: ResolvedRunStyle,
        hyperlink: Option<Arc<str>>,
        revision_decoration: Option<RevisionDecoration>,
    },
    FldChar {
        node_id: NodeId,
        kind: FldCharKind,
        utf16_offset: u32,
        legacy_form: Option<LegacyFormField>,
        style: ResolvedRunStyle,
    },
    InstrText {
        text: String,
        style: ResolvedRunStyle,
    },
    BookmarkStart {
        id: String,
        name: String,
        utf16_offset: u32,
    },
    BookmarkEnd {
        id: String,
        utf16_offset: u32,
    },
    /// Directional embedding/override wrapper (`w:dir` / `w:bdo`) zero-width marker.
    BidiControl {
        node_id: NodeId,
        utf16_offset: u32,
        dir: BidiOverrideDir,
        style: ResolvedRunStyle,
    },
}

/// Walked inline representation of a paragraph aligned with `project_paragraph_for_markup_mode`.
#[derive(Debug, Clone, Default)]
pub struct WalkedParagraph {
    /// Ordered inline tokens in logical order.
    pub tokens: Vec<InlineToken>,
    /// Total projected UTF-16 length matching `project_paragraph_for_markup_mode`.
    pub total_utf16_len: u32,
    /// Inline/block SDT or legacy form control descriptors attached to this paragraph.
    pub sdt_controls: Vec<SdtControlBox>,
    /// Resolved bookmark spans `(name, start_utf16, end_utf16)`.
    pub bookmark_spans: Vec<(String, u32, u32)>,
    /// All inline `<w:bookmarkStart>` `(id, name)` pairs encountered in this paragraph.
    pub bookmark_start_ids: Vec<(String, String)>,
    /// All inline `<w:bookmarkEnd>` `id`s encountered in this paragraph.
    pub bookmark_end_ids: Vec<String>,
    /// Comment highlight ranges touching this paragraph (empty outside `AllMarkup`/`SimpleMarkup`).
    pub comment_spans: Vec<ParaCommentSpan>,
    /// Visible or collapsed tracked-change UTF-16 intervals on this paragraph.
    pub change_markers: Vec<ParaChangeMarker>,
    /// Paragraph-level (`w:pPrChange`, paragraph mark, or block revision) change bar author color.
    pub ppr_change_author: Option<AuthorColorIndex>,
}

/// Walks a block container (`w:body`, `w:hdr`, `w:ftr`, `w:tc`, `w:txbxContent`) recursively,
/// flattening `NodeKind::ContentControl` and final-markup revision wrappers.
#[must_use]
pub fn walk_story_blocks(
    part_id: &PartId,
    container: &OoxmlElement,
) -> (Vec<StoryBlock>, Option<Arc<OoxmlElement>>) {
    walk_story_blocks_for_mode(
        part_id,
        container,
        MarkupViewMode::NoMarkup,
        &MarkupFilter::default(),
    )
}

/// Walks a block container recursively using the requested [`MarkupViewMode`] and [`MarkupFilter`],
/// resolving `<w:subDoc>` `External` target paths from `pkg` without performing filesystem I/O.
#[must_use]
pub fn walk_story_blocks_with_package_for_mode(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    container: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> (Vec<StoryBlock>, Option<Arc<OoxmlElement>>) {
    let scope = MceScope::from_part_and_container(pkg.part(part_id), container);
    let (mut blocks, trailing) =
        walk_story_blocks_with_scope_for_mode(part_id, container, mode, filter, &scope);
    for blk in &mut blocks {
        if let StoryBlock::SubDocument {
            rel_id,
            target_path,
            ..
        } = blk
            && let Some(rel) = pkg.relationships().find_by_id(Some(part_id), rel_id)
            && rel.rel_type == REL_TYPE_SUBDOCUMENT
            && rel.target_mode == TargetMode::External
        {
            target_path.clone_from(&rel.raw_target);
        }
    }
    (blocks, trailing)
}

/// Walks a block container recursively using the requested [`MarkupViewMode`] and [`MarkupFilter`].
#[must_use]
pub fn walk_story_blocks_for_mode(
    part_id: &PartId,
    container: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> (Vec<StoryBlock>, Option<Arc<OoxmlElement>>) {
    let scope = MceScope::from_part_and_container(None, container);
    walk_story_blocks_with_scope_for_mode(part_id, container, mode, filter, &scope)
}

/// Walks a block container recursively using an explicit ancestor [`MceScope`].
#[must_use]
pub fn walk_story_blocks_with_scope_for_mode(
    part_id: &PartId,
    container: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    scope: &MceScope,
) -> (Vec<StoryBlock>, Option<Arc<OoxmlElement>>) {
    let mut blocks = Vec::new();
    let mut trailing_sect_pr = None;
    let mut active_sdts = Vec::new();
    let mut pending_bm_starts = Vec::new();
    let mut pending_bm_ends = Vec::new();
    let mut ctx = BlockWalkCtx {
        part_id,
        mode,
        filter,
        mce: MceContext::standard(),
        active_sdts: &mut active_sdts,
        blocks: &mut blocks,
        trailing_sect_pr: &mut trailing_sect_pr,
        pending_bm_starts: &mut pending_bm_starts,
        pending_bm_ends: &mut pending_bm_ends,
    };
    ctx.walk_children(&container.children, 0, None, false, scope);
    if !pending_bm_ends.is_empty()
        && let Some(StoryBlock::Paragraph(last_p)) = blocks
            .iter_mut()
            .rev()
            .find(|b| matches!(b, StoryBlock::Paragraph(_)))
    {
        last_p.trailing_block_bookmark_ends.extend(pending_bm_ends);
    }
    (blocks, trailing_sect_pr)
}

/// Walks blocks inside a `<w:tc>` table cell (used by Task 6).
#[must_use]
pub fn walk_table_cell_blocks(part_id: &PartId, cell: &OoxmlElement) -> Vec<StoryBlock> {
    walk_story_blocks(part_id, cell).0
}

/// Walks blocks inside a `<w:tc>` table cell using the requested [`MarkupViewMode`]
/// and an explicit parent [`MceScope`] (including `<w:document>`/`<w:body>`/wrapper declarations).
#[must_use]
pub fn walk_table_cell_blocks_with_scope_for_mode(
    part_id: &PartId,
    cell: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    scope: &MceScope,
) -> Vec<StoryBlock> {
    walk_story_blocks_with_scope_for_mode(part_id, cell, mode, filter, scope).0
}

/// Walks blocks inside a `<w:tc>` table cell using the requested [`MarkupViewMode`].
#[must_use]
pub fn walk_table_cell_blocks_for_mode(
    part_id: &PartId,
    cell: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> Vec<StoryBlock> {
    walk_story_blocks_for_mode(part_id, cell, mode, filter).0
}

struct BlockWalkCtx<'a> {
    part_id: &'a PartId,
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
    mce: MceContext,
    active_sdts: &'a mut Vec<SdtMetadata>,
    blocks: &'a mut Vec<StoryBlock>,
    trailing_sect_pr: &'a mut Option<Arc<OoxmlElement>>,
    pending_bm_starts: &'a mut Vec<(String, String)>,
    pending_bm_ends: &'a mut Vec<String>,
}

impl<'a> BlockWalkCtx<'a> {
    fn walk_children(
        &mut self,
        children: &[OoxmlNode],
        depth: usize,
        block_rev: Option<&(RevisionKind, Option<String>)>,
        allow_del_text: bool,
        scope: &MceScope,
    ) {
        if depth > MAX_WALK_DEPTH {
            return;
        }
        let logical = self.mce.logical_children(children, scope, depth, MAX_WALK_DEPTH);
        for item in logical.iter(scope) {
            let Some(elem) = item.node.as_element() else {
                continue;
            };
            self.walk_element(elem, depth, block_rev, allow_del_text, item.scope);
        }
    }

    fn walk_element(
        &mut self,
        elem: &Arc<OoxmlElement>,
        depth: usize,
        block_rev: Option<&(RevisionKind, Option<String>)>,
        allow_del_text: bool,
        scope: &MceScope,
    ) {
        if elem.is_wml("sectPr") {
            *self.trailing_sect_pr = Some(Arc::clone(elem));
            return;
        }
        let child_scope = scope.push_element(elem);
        if let Some(rev_kind) = block_revision_kind(elem) {
            self.walk_block_revision(
                elem,
                rev_kind,
                depth,
                block_rev,
                allow_del_text,
                child_scope.as_ref(),
            );
            return;
        }
        match elem.kind {
            NodeKind::Paragraph => {
                self.walk_paragraph_element(
                    elem,
                    block_rev,
                    allow_del_text,
                    child_scope.as_ref(),
                );
            }
            NodeKind::BookmarkStart => {
                if let (Some(id), Some(name)) = (elem.wml_attr("id"), elem.wml_attr("name")) {
                    self.pending_bm_starts
                        .push((id.to_owned(), name.to_owned()));
                }
            }
            NodeKind::BookmarkEnd => {
                if let Some(id) = elem.wml_attr("id") {
                    if let Some(StoryBlock::Paragraph(last_p)) = self.blocks.last_mut() {
                        last_p.trailing_block_bookmark_ends.push(id.to_owned());
                    } else {
                        self.pending_bm_ends.push(id.to_owned());
                    }
                }
            }
            NodeKind::Table => {
                self.blocks.push(StoryBlock::Table(StoryTable {
                    part_id: self.part_id.clone(),
                    element: Arc::clone(elem),
                    enclosing_block_rev: block_rev.cloned(),
                    block_allow_del_text: allow_del_text,
                    mce_scope: child_scope.into_owned(),
                }));
            }
            NodeKind::SubDoc => {
                self.push_subdoc(elem);
            }
            NodeKind::ContentControl => {
                self.walk_content_control_block(
                    elem,
                    depth,
                    block_rev,
                    allow_del_text,
                    child_scope.as_ref(),
                );
            }
            NodeKind::Generic if is_transparent_block_wrapper(elem) => {
                self.walk_children(
                    &elem.children,
                    depth + 1,
                    block_rev,
                    allow_del_text,
                    child_scope.as_ref(),
                );
            }
            _ => {}
        }
    }

    fn push_subdoc(&mut self, elem: &OoxmlElement) {
        let rel_id = elem
            .attr(&XmlNamespace::Rels, "id")
            .unwrap_or("")
            .to_owned();
        self.blocks.push(StoryBlock::SubDocument {
            node_id: elem.id,
            rel_id,
            target_path: String::new(),
        });
    }

    fn push_story_paragraph_with_bookmarks(&mut self, mut sp: StoryParagraph) {
        sp.leading_block_bookmarks = std::mem::take(self.pending_bm_starts);
        sp.trailing_block_bookmark_ends = std::mem::take(self.pending_bm_ends);
        self.blocks.push(StoryBlock::Paragraph(sp));
    }

    fn walk_paragraph_element(
        &mut self,
        elem: &Arc<OoxmlElement>,
        block_rev: Option<&(RevisionKind, Option<String>)>,
        allow_del_text: bool,
        scope: &MceScope,
    ) {
        let mut subdocs = Vec::new();
        let mut has_other_content = false;
        for child in &elem.children {
            match child {
                OoxmlNode::Element(ce) => {
                    if ce.kind == NodeKind::SubDoc || ce.is_wml("subDoc") {
                        subdocs.push(ce);
                    } else if ce.kind != NodeKind::ParagraphProperties && !ce.is_wml("pPr") {
                        has_other_content = true;
                    }
                }
                OoxmlNode::Text(t) if !t.value.trim().is_empty() => {
                    has_other_content = true;
                }
                _ => {}
            }
        }

        let sp = build_story_paragraph(
            self.part_id,
            elem,
            self.active_sdts,
            self.mode,
            block_rev.cloned(),
            allow_del_text,
            scope.clone(),
        );
        if subdocs.is_empty() {
            self.push_story_paragraph_with_bookmarks(sp);
            return;
        }
        if has_other_content {
            self.push_story_paragraph_with_bookmarks(sp);
            for subdoc in subdocs {
                self.push_subdoc(subdoc);
            }
        } else {
            for subdoc in subdocs {
                self.push_subdoc(subdoc);
            }
            if sp.sect_pr.is_some() {
                self.push_story_paragraph_with_bookmarks(sp);
            }
        }
    }

    fn walk_block_revision(
        &mut self,
        elem: &OoxmlElement,
        rev_kind: RevisionKind,
        depth: usize,
        block_rev: Option<&(RevisionKind, Option<String>)>,
        allow_del_text: bool,
        scope: &MceScope,
    ) {
        let is_ins_like = matches!(rev_kind, RevisionKind::Insertion | RevisionKind::MoveTo);
        match self.mode {
            MarkupViewMode::NoMarkup => {
                if is_ins_like {
                    self.walk_children(&elem.children, depth + 1, None, false, scope);
                }
            }
            MarkupViewMode::Original => {
                if !is_ins_like {
                    self.walk_children(&elem.children, depth + 1, None, true, scope);
                }
            }
            MarkupViewMode::SimpleMarkup => {
                if is_ins_like {
                    let next_rev = if self.filter.show_insertions_deletions
                        && rev_author_visible(elem, self.filter)
                    {
                        Some((rev_kind, elem_author_opt(elem).map(str::to_owned)))
                    } else {
                        block_rev.cloned()
                    };
                    self.walk_children(
                        &elem.children,
                        depth + 1,
                        next_rev.as_ref(),
                        false,
                        scope,
                    );
                }
            }
            MarkupViewMode::AllMarkup => {
                let visible =
                    self.filter.show_insertions_deletions && rev_author_visible(elem, self.filter);
                if is_ins_like {
                    let next_rev = if visible {
                        Some((rev_kind, elem_author_opt(elem).map(str::to_owned)))
                    } else {
                        block_rev.cloned()
                    };
                    self.walk_children(
                        &elem.children,
                        depth + 1,
                        next_rev.as_ref(),
                        allow_del_text,
                        scope,
                    );
                } else if visible {
                    let next_rev = (rev_kind, elem_author_opt(elem).map(str::to_owned));
                    self.walk_children(&elem.children, depth + 1, Some(&next_rev), true, scope);
                }
            }
        }
    }

    fn walk_content_control_block(
        &mut self,
        sdt: &OoxmlElement,
        depth: usize,
        block_rev: Option<&(RevisionKind, Option<String>)>,
        allow_del_text: bool,
        scope: &MceScope,
    ) {
        let mut meta = parse_sdt_metadata(sdt);
        let content = find_sdt_content(sdt);
        if let Some(m) = meta.as_mut()
            && let Some(c) = content
        {
            let content_scope = scope.push_element(c);
            m.block_full_text = Some(collect_block_sdt_plain_text(
                c,
                self.mode,
                allow_del_text,
                &self.mce,
                content_scope.as_ref(),
            ));
            m.block_has_picture =
                sdt_content_has_drawing(c, &self.mce, content_scope.as_ref(), 0);
        }
        let pushed = meta.is_some();
        if let Some(m) = meta {
            self.active_sdts.push(m);
        }
        if let Some(c) = content {
            let content_scope = scope.push_element(c);
            self.walk_children(
                &c.children,
                depth + 1,
                block_rev,
                allow_del_text,
                content_scope.as_ref(),
            );
        }
        if pushed {
            self.active_sdts.pop();
        }
    }
}

fn find_sect_pr_child(p_pr: Option<&OoxmlElement>) -> Option<Arc<OoxmlElement>> {
    p_pr?
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("sectPr"))
        .cloned()
}

fn build_story_paragraph(
    part_id: &PartId,
    elem: &Arc<OoxmlElement>,
    active_sdts: &[SdtMetadata],
    mode: MarkupViewMode,
    enclosing_block_rev: Option<(RevisionKind, Option<String>)>,
    block_allow_del_text: bool,
    mce_scope: MceScope,
) -> StoryParagraph {
    let p_pr = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ParagraphProperties || c.is_wml("pPr"))
        .cloned();
    let effective_p_pr = effective_p_pr_for_mode(p_pr.as_deref(), mode);
    let sect_pr =
        find_sect_pr_child(effective_p_pr).or_else(|| find_sect_pr_child(p_pr.as_deref()));
    StoryParagraph {
        part_id: part_id.clone(),
        element: Arc::clone(elem),
        p_pr,
        sect_pr,
        enclosing_sdts: active_sdts.to_vec(),
        enclosing_block_rev,
        block_allow_del_text,
        leading_block_bookmarks: Vec::new(),
        trailing_block_bookmark_ends: Vec::new(),
        mce_scope,
    }
}

pub(crate) fn block_revision_kind(elem: &OoxmlElement) -> Option<RevisionKind> {
    match elem.kind {
        NodeKind::RevisionInsert => Some(RevisionKind::Insertion),
        NodeKind::RevisionMoveTo => Some(RevisionKind::MoveTo),
        NodeKind::RevisionDelete => Some(RevisionKind::Deletion),
        NodeKind::RevisionMoveFrom => Some(RevisionKind::MoveFrom),
        NodeKind::Generic if elem.namespace == XmlNamespace::Wml => {
            match elem.local_name.as_ref() {
                "ins" => Some(RevisionKind::Insertion),
                "moveTo" => Some(RevisionKind::MoveTo),
                "del" => Some(RevisionKind::Deletion),
                "moveFrom" => Some(RevisionKind::MoveFrom),
                _ => None,
            }
        }
        _ => None,
    }
}

pub(crate) fn elem_author_opt(elem: &OoxmlElement) -> Option<&str> {
    elem.wml_attr("author")
        .or_else(|| elem.attr(&XmlNamespace::None, "author"))
}

fn elem_wml_id_opt(elem: &OoxmlElement) -> Option<&str> {
    elem.wml_attr("id")
        .or_else(|| elem.attr(&XmlNamespace::None, "id"))
}

pub(crate) fn rev_author_visible(elem: &OoxmlElement, filter: &MarkupFilter) -> bool {
    filter.is_author_visible(elem_author_opt(elem).unwrap_or(""))
}

fn is_transparent_block_wrapper(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "ins" | "moveTo" | "customXml" | "smartTag" | "sdt" | "sdtContent"
        )
}

fn find_sdt_content(sdt: &OoxmlElement) -> Option<&OoxmlElement> {
    sdt.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
        .map(Arc::as_ref)
}

/// Parses `<w:sdtPr>` metadata from a `NodeKind::ContentControl` element.
#[must_use]
pub fn parse_sdt_metadata(sdt: &OoxmlElement) -> Option<SdtMetadata> {
    let form_props = parse_sdt_form_props(sdt);
    let is_form_eligible = is_form_eligible_sdt(sdt);
    let sdt_pr = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ContentControlProperties || c.is_wml("sdtPr"));
    let Some(pr) = sdt_pr else {
        return Some(SdtMetadata {
            node_id: sdt.id,
            alias: None,
            tag: None,
            showing_placeholder: form_props.showing_placeholder,
            kind: SdtKind::RichText,
            form_props,
            is_form_eligible,
            block_full_text: None,
            block_has_picture: false,
        });
    };

    let alias = find_wml_val(pr, "alias").map(Arc::from);
    let tag = find_wml_val(pr, "tag").map(Arc::from);
    let showing_placeholder = pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| c.is_wml("showingPlcHdr") && c.wml_attr("val").is_none_or(on_off_is_true));
    let kind = classify_sdt_kind(pr, sdt);

    Some(SdtMetadata {
        node_id: sdt.id,
        alias,
        tag,
        showing_placeholder,
        kind,
        form_props,
        is_form_eligible,
        block_full_text: None,
        block_has_picture: false,
    })
}

fn classify_sdt_kind(pr: &OoxmlElement, sdt: &OoxmlElement) -> SdtKind {
    for child in &pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        match ce.kind {
            NodeKind::ContentControlCheckbox => return parse_sdt_checkbox(ce),
            NodeKind::ContentControlDate => return parse_sdt_date(ce),
            NodeKind::ContentControlDropDownList => return parse_sdt_dropdown(ce, sdt, false),
            NodeKind::ContentControlComboBox => return parse_sdt_dropdown(ce, sdt, true),
            NodeKind::ContentControlPicture => return SdtKind::Picture,
            NodeKind::ContentControlText => return SdtKind::PlainText,
            _ if ce.is_w14("checkbox") => return parse_sdt_checkbox(ce),
            _ if ce.is_wml("date") => return parse_sdt_date(ce),
            _ if ce.is_wml("dropDownList") => return parse_sdt_dropdown(ce, sdt, false),
            _ if ce.is_wml("comboBox") => return parse_sdt_dropdown(ce, sdt, true),
            _ if ce.is_wml("picture") => return SdtKind::Picture,
            _ if ce.is_wml("text") => return SdtKind::PlainText,
            _ if ce.is_wml("group") => return SdtKind::Group,
            _ if ce.is_wml("equation") => return SdtKind::Equation,
            _ if ce.is_wml("citation") => return SdtKind::Citation,
            _ if ce.is_wml("bibliography") => return SdtKind::Bibliography,
            _ if ce.is_wml("docPartObj") => return SdtKind::DocPartObj,
            _ if ce.is_wml("docPartList") => return SdtKind::DocPartList,
            _ if ce.namespace == XmlNamespace::W15
                && ce.local_name.as_ref() == "repeatingSection" =>
            {
                return SdtKind::RepeatingSection;
            }
            _ if ce.namespace == XmlNamespace::W15
                && ce.local_name.as_ref() == "repeatingSectionItem" =>
            {
                return SdtKind::RepeatingSectionItem;
            }
            _ => {}
        }
    }
    SdtKind::RichText
}

fn parse_sdt_checkbox(checkbox: &OoxmlElement) -> SdtKind {
    let checked = checkbox
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlChecked || e.is_w14("checked"))
        .and_then(|e| {
            e.attr(&XmlNamespace::W14, "val")
                .or_else(|| e.attr(&XmlNamespace::None, "val"))
        })
        .is_some_and(on_off_is_true);

    let target_kind = if checked {
        NodeKind::ContentControlCheckedState
    } else {
        NodeKind::ContentControlUncheckedState
    };
    let target_local = if checked {
        "checkedState"
    } else {
        "uncheckedState"
    };
    let glyph = checkbox
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == target_kind || e.is_w14(target_local))
        .and_then(|e| {
            e.attr(&XmlNamespace::W14, "val")
                .or_else(|| e.attr(&XmlNamespace::None, "val"))
        })
        .and_then(|hex| u32::from_str_radix(hex.trim(), 16).ok())
        .and_then(char::from_u32)
        .unwrap_or(if checked { '\u{2612}' } else { '\u{2610}' });

    SdtKind::Checkbox { checked, glyph }
}

fn parse_sdt_date(date_elem: &OoxmlElement) -> SdtKind {
    let full_date = date_elem
        .wml_attr("fullDate")
        .or_else(|| date_elem.attr(&XmlNamespace::None, "fullDate"))
        .map(str::to_owned);
    let format = date_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlDateFormat || e.is_wml("dateFormat"))
        .and_then(|e| e.wml_attr("val"))
        .map(str::to_owned);
    SdtKind::Date { full_date, format }
}

fn parse_sdt_dropdown(list_elem: &OoxmlElement, sdt: &OoxmlElement, combo_box: bool) -> SdtKind {
    let raw_content = find_sdt_content(sdt)
        .map(|c| {
            let mce = MceContext::standard();
            let scope = MceScope::from_part_and_container(None, c);
            collect_plain_text_shallow(c, MarkupViewMode::NoMarkup, false, &mce, &scope)
        })
        .unwrap_or_default();
    let mut matched_display: Option<String> = None;
    let mut items = Vec::new();
    for child in &list_elem.children {
        let Some(item) = child.as_element() else {
            continue;
        };
        if item.kind != NodeKind::ContentControlListItem && !item.is_wml("listItem") {
            continue;
        }
        let display = item.wml_attr("displayText");
        let value = item.wml_attr("value");
        items.push((
            display.unwrap_or("").to_owned(),
            value.or(display).unwrap_or("").to_owned(),
        ));
        if matched_display.is_none()
            && (display == Some(raw_content.as_str()) || value == Some(raw_content.as_str()))
        {
            matched_display = display.or(value).map(str::to_owned);
        }
    }
    let display_text = matched_display.or_else(|| (!raw_content.is_empty()).then_some(raw_content));
    SdtKind::Dropdown {
        combo_box,
        display_text,
        items,
    }
}

fn collect_block_sdt_plain_text(
    content: &OoxmlElement,
    mode: MarkupViewMode,
    allow_del_text: bool,
    mce: &MceContext,
    scope: &MceScope,
) -> String {
    let mut scan = SdtTextScan {
        mce,
        mode,
        found_para: false,
        out: String::new(),
    };
    scan.walk_block(content, 0, allow_del_text, scope);
    if scan.found_para {
        scan.out
    } else {
        collect_plain_text_shallow(content, mode, allow_del_text, mce, scope)
    }
}

struct SdtTextScan<'a> {
    mce: &'a MceContext,
    mode: MarkupViewMode,
    found_para: bool,
    out: String,
}

impl SdtTextScan<'_> {
    fn walk_block(
        &mut self,
        elem: &OoxmlElement,
        depth: usize,
        allow_del_text: bool,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
            return;
        }
        if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            self.found_para = true;
            let txt = collect_plain_text_shallow(elem, self.mode, allow_del_text, self.mce, scope);
            if !self.out.is_empty() {
                self.out.push('\n');
            }
            self.out.push_str(&txt);
            return;
        }
        let next_del = if let Some(rev_kind) = block_revision_kind(elem) {
            let is_ins_like = matches!(rev_kind, RevisionKind::Insertion | RevisionKind::MoveTo);
            let (walk, del) = match self.mode {
                MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => (is_ins_like, false),
                MarkupViewMode::Original => (!is_ins_like, true),
                MarkupViewMode::AllMarkup => (true, allow_del_text || !is_ins_like),
            };
            if !walk {
                return;
            }
            del
        } else {
            allow_del_text
        };
        let logical = self
            .mce
            .logical_children(&elem.children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            if let Some(ce) = item.node.as_element() {
                let next_scope = item.scope.push_element(ce);
                self.walk_block(ce, depth + 1, next_del, next_scope.as_ref());
            }
        }
    }
}

fn collect_plain_text_shallow(
    elem: &OoxmlElement,
    mode: MarkupViewMode,
    allow_del_text: bool,
    mce: &MceContext,
    scope: &MceScope,
) -> String {
    let mut scan = PlainTextScan {
        mce,
        mode,
        out: String::new(),
    };
    scan.walk(elem, 0, allow_del_text, scope);
    scan.out
}

struct PlainTextScan<'a> {
    mce: &'a MceContext,
    mode: MarkupViewMode,
    out: String,
}

impl PlainTextScan<'_> {
    fn walk(&mut self, elem: &OoxmlElement, depth: usize, allow_del_text: bool, scope: &MceScope) {
        if depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
            return;
        }
        if let Some(rev_kind) = block_revision_kind(elem) {
            let is_ins_like = matches!(rev_kind, RevisionKind::Insertion | RevisionKind::MoveTo);
            let (walk, next_del) = match self.mode {
                MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => (is_ins_like, false),
                MarkupViewMode::Original => (!is_ins_like, true),
                MarkupViewMode::AllMarkup => (true, allow_del_text || !is_ins_like),
            };
            if walk {
                self.walk_children(&elem.children, depth + 1, next_del, scope);
            }
            return;
        }
        if is_skipped_non_revision_inline(elem) {
            return;
        }
        if elem.kind == NodeKind::Text
            || elem.is_wml("t")
            || (allow_del_text
                && (elem.kind == NodeKind::DeletedText
                    || (elem.kind == NodeKind::Generic && elem.is_wml("delText"))))
        {
            let logical =
                self.mce
                    .logical_children(&elem.children, scope, depth, MAX_INLINE_DEPTH);
            for item in logical.iter(scope) {
                if let Some(t) = item.node.as_text() {
                    self.out.push_str(&t.value);
                }
            }
            return;
        }
        self.walk_children(&elem.children, depth + 1, allow_del_text, scope);
    }

    fn walk_children(
        &mut self,
        children: &[OoxmlNode],
        depth: usize,
        allow_del_text: bool,
        scope: &MceScope,
    ) {
        let logical = self
            .mce
            .logical_children(children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            if let Some(ce) = item.node.as_element() {
                let next_scope = item.scope.push_element(ce);
                self.walk(ce, depth, allow_del_text, next_scope.as_ref());
            }
        }
    }
}

fn sdt_content_has_drawing(
    elem: &OoxmlElement,
    mce: &MceContext,
    scope: &MceScope,
    depth: usize,
) -> bool {
    if depth > MAX_INLINE_DEPTH {
        return false;
    }
    if matches!(
        elem.kind,
        NodeKind::Drawing
            | NodeKind::InlineDrawing
            | NodeKind::AnchoredDrawing
            | NodeKind::PictureBlip
    ) || elem.is_wml("drawing")
    {
        return true;
    }
    let logical = mce.logical_children(&elem.children, scope, depth, MAX_INLINE_DEPTH);
    logical.iter(scope).any(|item| {
        item.node.as_element().is_some_and(|c| {
            let next_scope = item.scope.push_element(c);
            sdt_content_has_drawing(c, mce, next_scope.as_ref(), depth + 1)
        })
    })
}

fn compute_sdt_validation_error(meta: &SdtMetadata, eff_val: &str) -> Option<String> {
    if !meta.is_form_eligible || (!meta.form_props.required && meta.form_props.validation.is_none())
    {
        return None;
    }
    let rule = meta
        .form_props
        .validation
        .as_ref()
        .unwrap_or(&FormValidationRule::None);
    validate_form_field_value(rule, meta.form_props.required, eff_val).err()
}

fn simple_sdt_control_kind(kind: &SdtKind) -> &'static str {
    match kind {
        SdtKind::PlainText => "plainText",
        SdtKind::RichText => "richText",
        SdtKind::Group => "group",
        SdtKind::Equation => "equation",
        SdtKind::Citation => "citation",
        SdtKind::Bibliography => "bibliography",
        SdtKind::DocPartObj => "docPartObj",
        SdtKind::DocPartList => "docPartList",
        SdtKind::RepeatingSection => "repeatingSection",
        SdtKind::RepeatingSectionItem => "repeatingSectionItem",
        SdtKind::Checkbox { .. } => "checkbox",
        SdtKind::Date { .. } => "date",
        SdtKind::Dropdown {
            combo_box: true, ..
        } => "comboBox",
        SdtKind::Dropdown {
            combo_box: false, ..
        } => "dropDownList",
        SdtKind::Picture => "picture",
    }
}

impl SdtMetadata {
    /// Converts this SDT metadata into a [`SdtControlBox`] summarizing display text, check state,
    /// form options, and live validation errors.
    #[must_use]
    pub fn to_control_box(&self, fallback_text: &str, has_picture: bool) -> SdtControlBox {
        let eff_text = if self.showing_placeholder {
            ""
        } else {
            fallback_text
        };
        let (control_kind, display_value, checked, items, date_format, eff_val) = match &self.kind {
            SdtKind::PlainText
            | SdtKind::RichText
            | SdtKind::Group
            | SdtKind::Equation
            | SdtKind::Citation
            | SdtKind::Bibliography
            | SdtKind::DocPartObj
            | SdtKind::DocPartList
            | SdtKind::RepeatingSection
            | SdtKind::RepeatingSectionItem => (
                simple_sdt_control_kind(&self.kind),
                fallback_text.to_owned(),
                None,
                Arc::from([]),
                None,
                eff_text,
            ),
            SdtKind::Checkbox { checked, glyph } => (
                "checkbox",
                glyph.to_string(),
                Some(*checked),
                Arc::from([]),
                None,
                if *checked { "true" } else { "" },
            ),
            SdtKind::Date { full_date, format } => {
                let txt = if fallback_text.is_empty() {
                    full_date.clone().unwrap_or_default()
                } else {
                    fallback_text.to_owned()
                };
                let eff = if self.showing_placeholder {
                    ""
                } else if !fallback_text.is_empty() {
                    fallback_text
                } else {
                    full_date.as_deref().unwrap_or("")
                };
                ("date", txt, None, Arc::from([]), format.clone(), eff)
            }
            SdtKind::Dropdown {
                combo_box,
                display_text,
                items,
            } => {
                let name = if *combo_box {
                    "comboBox"
                } else {
                    "dropDownList"
                };
                let txt = display_text
                    .clone()
                    .unwrap_or_else(|| fallback_text.to_owned());
                let eff = if self.showing_placeholder {
                    ""
                } else if !fallback_text.is_empty() {
                    fallback_text
                } else {
                    display_text.as_deref().unwrap_or("")
                };
                (name, txt, None, Arc::from(items.as_slice()), None, eff)
            }
            SdtKind::Picture => (
                "picture",
                fallback_text.to_owned(),
                None,
                Arc::from([]),
                None,
                if has_picture { "image" } else { "" },
            ),
        };
        let validation_error = compute_sdt_validation_error(self, eff_val);
        SdtControlBox {
            node_id: self.node_id,
            control_kind: Arc::from(control_kind),
            alias: self.alias.clone(),
            tag: self.tag.clone(),
            display_value: Arc::from(display_value),
            checked,
            utf16_range: None,
            rect: kurbo::Rect::ZERO,
            lock: self.form_props.lock,
            is_placeholder: self.showing_placeholder,
            items,
            date_format,
            tab_index: self.form_props.tab_index,
            validation_error,
        }
    }
}

impl LegacyFormField {
    /// Converts legacy `<w:ffData>` metadata into an [`SdtControlBox`].
    #[must_use]
    pub fn to_control_box(&self) -> SdtControlBox {
        let (kind_str, display_value, checked) = match &self.kind {
            LegacyFormKind::CheckBox { checked } => (
                "legacyCheckBox",
                if *checked { "\u{2611}" } else { "\u{2610}" }.to_owned(),
                Some(*checked),
            ),
            LegacyFormKind::DropDown { selected } => {
                ("legacyDropDown", selected.clone().unwrap_or_default(), None)
            }
            LegacyFormKind::TextInput { default_text } => {
                ("legacyTextInput", default_text.clone(), None)
            }
        };
        SdtControlBox {
            node_id: self.fld_char_id,
            control_kind: Arc::from(kind_str),
            alias: self.name.clone(),
            tag: None,
            display_value: Arc::from(display_value),
            checked,
            utf16_range: None,
            rect: kurbo::Rect::ZERO,
            lock: ContentControlLock::Unlocked,
            is_placeholder: false,
            items: Arc::from([]),
            date_format: None,
            tab_index: None,
            validation_error: None,
        }
    }
}

fn parse_legacy_ff_data(fld_char: &OoxmlElement) -> Option<LegacyFormField> {
    let ff_data = fld_char
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("ffData"))?;
    let name = find_wml_val(ff_data, "name").map(Arc::from);
    let enabled = ff_data
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("enabled"))
        .and_then(|c| c.wml_attr("val"))
        .is_none_or(on_off_is_true);

    for child in &ff_data.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("checkBox") {
            let checked_val =
                find_wml_child(ce, "checked").map(|c| c.wml_attr("val").is_none_or(on_off_is_true));
            let default_val =
                find_wml_child(ce, "default").map(|c| c.wml_attr("val").is_none_or(on_off_is_true));
            let checked = checked_val.or(default_val).unwrap_or(false);
            return Some(LegacyFormField {
                fld_char_id: fld_char.id,
                name,
                enabled,
                kind: LegacyFormKind::CheckBox { checked },
            });
        }
        if ce.is_wml("ddList") {
            return Some(parse_legacy_dropdown(fld_char.id, name, enabled, ce));
        }
        if ce.is_wml("textInput") {
            let default_text = find_wml_val(ce, "default").unwrap_or("").to_owned();
            return Some(LegacyFormField {
                fld_char_id: fld_char.id,
                name,
                enabled,
                kind: LegacyFormKind::TextInput { default_text },
            });
        }
    }
    None
}

fn parse_legacy_dropdown(
    fld_char_id: NodeId,
    name: Option<Arc<str>>,
    enabled: bool,
    dd: &OoxmlElement,
) -> LegacyFormField {
    let entries: Vec<&str> = dd
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("listEntry"))
        .filter_map(|e| e.wml_attr("val"))
        .collect();
    let idx = find_wml_val(dd, "result")
        .or_else(|| find_wml_val(dd, "default"))
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let selected = entries.get(idx).map(|s| (*s).to_owned());
    LegacyFormField {
        fld_char_id,
        name,
        enabled,
        kind: LegacyFormKind::DropDown { selected },
    }
}

/// Walks a paragraph element using final-markup semantics (`NoMarkup`).
#[must_use]
pub fn walk_paragraph_inlines(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    cascade: &StyleCascade,
    para_style: &ResolvedParagraphStyle,
    paragraph: &OoxmlElement,
) -> WalkedParagraph {
    let default_filter = MarkupFilter::default();
    let mut no_comments = Vec::new();
    walk_paragraph_inlines_for_mode(
        pkg,
        part_id,
        cascade,
        para_style,
        paragraph,
        MarkupWalkOptions::no_markup(&default_filter),
        &mut no_comments,
    )
}

/// Walks a paragraph element using the ancestor [`MceScope`] preserved on [`StoryParagraph`].
#[must_use]
pub fn walk_paragraph_inlines_for_story(
    pkg: &OoxmlPackage,
    cascade: &StyleCascade,
    para_style: &ResolvedParagraphStyle,
    story: &StoryParagraph,
    markup: MarkupWalkOptions<'_>,
    open_comments: &mut Vec<String>,
) -> WalkedParagraph {
    walk_paragraph_inlines_inner(
        pkg,
        cascade,
        para_style,
        InlineWalkSource {
            part_id: &story.part_id,
            paragraph: &story.element,
            para_scope: &story.mce_scope,
        },
        markup,
        open_comments,
    )
}

/// Walks a paragraph element aligned 1:1 with `rocx_store::project_paragraph_for_markup_mode`.
#[must_use]
pub fn walk_paragraph_inlines_for_mode(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    cascade: &StyleCascade,
    para_style: &ResolvedParagraphStyle,
    paragraph: &OoxmlElement,
    markup: MarkupWalkOptions<'_>,
    open_comments: &mut Vec<String>,
) -> WalkedParagraph {
    let para_scope = MceScope::from_part_and_container(pkg.part(part_id), paragraph);
    walk_paragraph_inlines_inner(
        pkg,
        cascade,
        para_style,
        InlineWalkSource {
            part_id,
            paragraph,
            para_scope: &para_scope,
        },
        markup,
        open_comments,
    )
}

struct InlineWalkSource<'a> {
    part_id: &'a PartId,
    paragraph: &'a OoxmlElement,
    para_scope: &'a MceScope,
}

fn walk_paragraph_inlines_inner(
    pkg: &OoxmlPackage,
    cascade: &StyleCascade,
    para_style: &ResolvedParagraphStyle,
    source: InlineWalkSource<'_>,
    markup: MarkupWalkOptions<'_>,
    open_comments: &mut Vec<String>,
) -> WalkedParagraph {
    let part_id = source.part_id;
    let paragraph = source.paragraph;
    let collect_comments = matches!(
        markup.mode,
        MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
    ) && markup.filter.show_comments;
    let collect_changes = matches!(
        markup.mode,
        MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
    );

    let mut para_comment_starts = BTreeMap::new();
    if collect_comments {
        for cid in open_comments.iter() {
            para_comment_starts.insert(cid.clone(), (0, false));
        }
    }

    let (block_rev_dec, ppr_change_author) = detect_ppr_and_block_change_author(paragraph, &markup);

    let mut ctx = InlineWalkContext {
        pkg,
        part_id,
        cascade,
        default_run_style: &para_style.default_run_style,
        mode: markup.mode,
        filter: markup.filter,
        catalog: markup.catalog,
        mce: MceContext::standard(),
        collect_comments,
        collect_changes,
        open_comments,
        para_comment_starts,
        point_comment_refs: Vec::new(),
        comment_spans: Vec::new(),
        change_markers: Vec::new(),
        tokens: Vec::new(),
        utf16_cursor: 0,
        sdt_controls: Vec::new(),
        open_bookmarks: BTreeMap::new(),
        id_to_bookmark_name: BTreeMap::new(),
        bookmark_spans: Vec::new(),
        bookmark_start_ids: Vec::new(),
        bookmark_end_ids: Vec::new(),
    };
    ctx.walk_children(
        &paragraph.children,
        0,
        InlineInheritedState {
            hyperlink: None,
            bidi_dir: None,
            active_rev: block_rev_dec,
            allow_del_text: markup.block_allow_del_text,
        },
        source.para_scope,
    );

    if collect_comments {
        ctx.finalize_paragraph_comments();
    }

    // Close any unclosed bookmarks cleanly at paragraph end.
    let end_utf16 = ctx.utf16_cursor;
    for (id, start) in ctx.open_bookmarks {
        if let Some(name) = ctx.id_to_bookmark_name.get(&id) {
            ctx.bookmark_spans.push((name.clone(), start, end_utf16));
        }
    }

    WalkedParagraph {
        tokens: ctx.tokens,
        total_utf16_len: ctx.utf16_cursor,
        sdt_controls: ctx.sdt_controls,
        bookmark_spans: ctx.bookmark_spans,
        bookmark_start_ids: ctx.bookmark_start_ids,
        bookmark_end_ids: ctx.bookmark_end_ids,
        comment_spans: ctx.comment_spans,
        change_markers: ctx.change_markers,
        ppr_change_author,
    }
}

fn detect_ppr_and_block_change_author(
    paragraph: &OoxmlElement,
    markup: &MarkupWalkOptions<'_>,
) -> (Option<RevisionDecoration>, Option<AuthorColorIndex>) {
    if !matches!(
        markup.mode,
        MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
    ) {
        return (None, None);
    }
    let author_color = |author: &str| {
        markup
            .catalog
            .map_or(AuthorColorIndex(0), |c| c.color_for_author(author))
    };

    let mut block_dec = None;
    let mut ppr_author = None;
    if let Some((kind, author_opt)) = markup.enclosing_block_rev
        && markup.filter.show_insertions_deletions
        && author_opt.is_none_or(|a| markup.filter.is_author_visible(a))
    {
        let color = author_color(author_opt.unwrap_or(""));
        ppr_author = Some(color);
        if markup.mode == MarkupViewMode::AllMarkup {
            block_dec = Some(RevisionDecoration {
                kind,
                author_color: color,
            });
        }
    }

    if let Some(ppr) = find_wml_child(paragraph, "pPr") {
        if markup.filter.show_formatting
            && let Some(chg) = last_wml_child(ppr, "pPrChange")
            && rev_author_visible(chg, markup.filter)
        {
            ppr_author.get_or_insert_with(|| author_color(elem_author_opt(chg).unwrap_or("")));
        }
        if let Some(mark_rpr) = find_wml_child(ppr, "rPr") {
            detect_mark_rpr_change_author(mark_rpr, markup, &author_color, &mut ppr_author);
        }
    }

    (block_dec, ppr_author)
}

fn detect_mark_rpr_change_author(
    mark_rpr: &OoxmlElement,
    markup: &MarkupWalkOptions<'_>,
    author_color: &impl Fn(&str) -> AuthorColorIndex,
    ppr_author: &mut Option<AuthorColorIndex>,
) {
    if markup.filter.show_formatting
        && let Some(chg) = last_wml_child(mark_rpr, "rPrChange")
        && rev_author_visible(chg, markup.filter)
    {
        ppr_author.get_or_insert_with(|| author_color(elem_author_opt(chg).unwrap_or("")));
    }
    if !markup.filter.show_insertions_deletions {
        return;
    }
    for child in &mark_rpr.children {
        if let Some(ce) = child.as_element()
            && block_revision_kind(ce).is_some()
            && rev_author_visible(ce, markup.filter)
        {
            ppr_author.get_or_insert_with(|| author_color(elem_author_opt(ce).unwrap_or("")));
            break;
        }
    }
}

/// Scans a `<w:p>` element for bookmark definitions and `REF` targets matching `mode` and `filter`.
pub(crate) fn scan_paragraph_bookmarks_and_refs_for_mode(
    paragraph: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> (Vec<String>, BTreeSet<String>) {
    let scope = MceScope::from_part_and_container(None, paragraph);
    let mut scan = ParaBookmarkRefScan {
        mode,
        filter,
        mce: MceContext::standard(),
        bookmarks: Vec::new(),
        ref_targets: BTreeSet::new(),
        field_stack: crate::fields::RefFieldInstrStack::new(),
    };
    scan.walk_children(&paragraph.children, 0, false, &scope);
    scan.field_stack.finish(&mut scan.ref_targets);
    (scan.bookmarks, scan.ref_targets)
}

struct ParaBookmarkRefScan<'a> {
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
    mce: MceContext,
    bookmarks: Vec<String>,
    ref_targets: BTreeSet<String>,
    field_stack: crate::fields::RefFieldInstrStack,
}

impl<'a> ParaBookmarkRefScan<'a> {
    fn walk_children(
        &mut self,
        children: &[OoxmlNode],
        depth: usize,
        allow_del: bool,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH {
            return;
        }
        let logical = self
            .mce
            .logical_children(children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            if let Some(elem) = item.node.as_element() {
                self.walk_element(elem, depth + 1, allow_del, item.scope);
            }
        }
    }

    fn walk_element(
        &mut self,
        elem: &OoxmlElement,
        depth: usize,
        allow_del: bool,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
            return;
        }
        let child_scope = scope.push_element(elem);
        if let Some(rev_kind) = block_revision_kind(elem) {
            let is_ins_like = matches!(rev_kind, RevisionKind::Insertion | RevisionKind::MoveTo);
            match self.mode {
                MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => {
                    if is_ins_like {
                        self.walk_children(&elem.children, depth, false, child_scope.as_ref());
                    }
                }
                MarkupViewMode::Original => {
                    if !is_ins_like {
                        self.walk_children(&elem.children, depth, true, child_scope.as_ref());
                    }
                }
                MarkupViewMode::AllMarkup => {
                    let visible = self.filter.show_insertions_deletions
                        && rev_author_visible(elem, self.filter);
                    if is_ins_like {
                        self.walk_children(&elem.children, depth, allow_del, child_scope.as_ref());
                    } else if visible {
                        self.walk_children(&elem.children, depth, true, child_scope.as_ref());
                    }
                }
            }
            return;
        }
        if is_skipped_non_revision_inline(elem) {
            return;
        }
        match elem.kind {
            NodeKind::BookmarkStart => self.record_bookmark(elem),
            NodeKind::Hyperlink => {
                self.walk_children(&elem.children, depth, allow_del, child_scope.as_ref());
            }
            NodeKind::ContentControl => {
                if let Some(content) = find_sdt_content(elem) {
                    let c_scope = child_scope.push_element(content);
                    self.walk_children(&content.children, depth, allow_del, c_scope.as_ref());
                }
            }
            NodeKind::FldSimple => {
                if let Some(instr) = elem.wml_attr("instr") {
                    self.field_stack.simple(instr, &mut self.ref_targets);
                }
                self.walk_children(&elem.children, depth, allow_del, child_scope.as_ref());
            }
            NodeKind::Run => self.walk_run(elem, depth, allow_del, child_scope.as_ref()),
            NodeKind::Generic => self.walk_generic(elem, depth, allow_del, child_scope.as_ref()),
            _ => {}
        }
    }

    fn walk_generic(
        &mut self,
        elem: &OoxmlElement,
        depth: usize,
        allow_del: bool,
        scope: &MceScope,
    ) {
        if crate::omml::is_omml_root(elem) || elem.is_wml("drawing") {
            return;
        }
        if elem.is_wml("r") {
            self.walk_run(elem, depth, allow_del, scope);
        } else if elem.is_wml("bookmarkStart") {
            self.record_bookmark(elem);
        } else if elem.is_wml("fldSimple") {
            if let Some(instr) = elem.wml_attr("instr") {
                self.field_stack.simple(instr, &mut self.ref_targets);
            }
            self.walk_children(&elem.children, depth, allow_del, scope);
        } else if elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "smartTag" | "customXml" | "dir" | "bdo"
            )
        {
            self.walk_children(&elem.children, depth, allow_del, scope);
        }
    }

    fn record_bookmark(&mut self, elem: &OoxmlElement) {
        if elem.wml_attr("id").is_some()
            && let Some(name) = elem.wml_attr("name")
        {
            self.bookmarks.push(name.to_owned());
        }
    }

    fn walk_run(&mut self, run: &OoxmlElement, depth: usize, allow_del: bool, scope: &MceScope) {
        let logical = self
            .mce
            .logical_children(&run.children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            let Some(ce) = item.node.as_element() else {
                continue;
            };
            if is_skipped_non_revision_run_child(ce) {
                continue;
            }
            if ce.kind == NodeKind::FldChar
                || (ce.kind == NodeKind::Generic && ce.is_wml("fldChar"))
            {
                match ce.wml_attr("fldCharType") {
                    Some("begin") => self.field_stack.begin(),
                    Some("separate") => self.field_stack.separate(),
                    Some("end") => self.field_stack.end(&mut self.ref_targets),
                    _ => {}
                }
            } else if ce.kind == NodeKind::InstrText
                || (ce.kind == NodeKind::Generic
                    && (ce.is_wml("instrText") || (allow_del && ce.is_wml("delInstrText"))))
            {
                let ce_scope = item.scope.push_element(ce);
                let text_logical = self.mce.logical_children(
                    &ce.children,
                    ce_scope.as_ref(),
                    depth,
                    MAX_INLINE_DEPTH,
                );
                for tn in text_logical.iter(ce_scope.as_ref()) {
                    if let Some(t) = tn.node.as_text() {
                        self.field_stack.push_instr(&t.value);
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct InlineInheritedState<'b> {
    hyperlink: Option<&'b Arc<str>>,
    bidi_dir: Option<BidiOverrideDir>,
    active_rev: Option<RevisionDecoration>,
    allow_del_text: bool,
}

struct InlineWalkContext<'a> {
    pkg: &'a OoxmlPackage,
    part_id: &'a PartId,
    cascade: &'a StyleCascade,
    default_run_style: &'a ResolvedRunStyle,
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
    catalog: Option<&'a MarkupCatalog>,
    mce: MceContext,
    collect_comments: bool,
    collect_changes: bool,
    open_comments: &'a mut Vec<String>,
    para_comment_starts: BTreeMap<String, (u32, bool)>,
    point_comment_refs: Vec<(String, u32)>,
    comment_spans: Vec<ParaCommentSpan>,
    change_markers: Vec<ParaChangeMarker>,
    tokens: Vec<InlineToken>,
    utf16_cursor: u32,
    sdt_controls: Vec<SdtControlBox>,
    open_bookmarks: BTreeMap<String, u32>,
    id_to_bookmark_name: BTreeMap<String, String>,
    bookmark_spans: Vec<(String, u32, u32)>,
    bookmark_start_ids: Vec<(String, String)>,
    bookmark_end_ids: Vec<String>,
}

impl<'a> InlineWalkContext<'a> {
    fn elem_author_color(&self, elem: &OoxmlElement) -> AuthorColorIndex {
        self.catalog.map_or(AuthorColorIndex(0), |c| {
            c.color_for_author(elem_author_opt(elem).unwrap_or(""))
        })
    }

    fn comment_color(&self, comment_id: &str) -> AuthorColorIndex {
        self.catalog
            .map_or(AuthorColorIndex(0), |c| c.color_for_comment(comment_id))
    }

    fn comment_visible(&self, comment_id: &str) -> bool {
        self.catalog
            .is_none_or(|c| c.is_comment_visible(comment_id, self.filter))
    }

    fn handle_comment_marker(&mut self, elem: &OoxmlElement) {
        if !self.collect_comments {
            return;
        }
        let Some(cid) = elem_wml_id_opt(elem) else {
            return;
        };
        if elem.kind == NodeKind::CommentRangeStart || elem.is_wml("commentRangeStart") {
            if !self.comment_visible(cid) {
                return;
            }
            if self.open_comments.len() < MAX_OPEN_COMMENTS
                && !self.open_comments.iter().any(|existing| existing == cid)
            {
                self.open_comments.push(cid.to_owned());
            }
            self.para_comment_starts
                .insert(cid.to_owned(), (self.utf16_cursor, true));
        } else if elem.kind == NodeKind::CommentRangeEnd || elem.is_wml("commentRangeEnd") {
            self.open_comments.retain(|existing| existing != cid);
            if let Some((start_u16, is_start_paragraph)) = self.para_comment_starts.remove(cid) {
                self.comment_spans.push(ParaCommentSpan {
                    comment_id: cid.to_owned(),
                    utf16_start: start_u16,
                    utf16_end: self.utf16_cursor.max(start_u16),
                    author_color: self.comment_color(cid),
                    is_start_paragraph,
                });
            }
        } else if (elem.kind == NodeKind::CommentReference || elem.is_wml("commentReference"))
            && self.comment_visible(cid)
        {
            self.point_comment_refs
                .push((cid.to_owned(), self.utf16_cursor));
        }
    }

    fn collect_comment_markers_only(
        &mut self,
        elem: &OoxmlElement,
        depth: usize,
        scope: &MceScope,
    ) {
        if !self.collect_comments || depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
            return;
        }
        let child_scope = scope.push_element(elem);
        let logical = self.mce.logical_children(
            &elem.children,
            child_scope.as_ref(),
            depth,
            MAX_INLINE_DEPTH,
        );
        for item in logical.iter(child_scope.as_ref()) {
            if let Some(ce) = item.node.as_element() {
                self.handle_comment_marker(ce);
                self.collect_comment_markers_only(ce, depth + 1, item.scope);
            }
        }
    }

    fn finalize_paragraph_comments(&mut self) {
        let end_u16 = self.utf16_cursor;
        let open = std::mem::take(&mut self.para_comment_starts);
        for (cid, (start_u16, is_start_paragraph)) in open {
            let color = self.comment_color(&cid);
            self.comment_spans.push(ParaCommentSpan {
                comment_id: cid,
                utf16_start: start_u16,
                utf16_end: end_u16.max(start_u16),
                author_color: color,
                is_start_paragraph,
            });
        }
        let point_refs = std::mem::take(&mut self.point_comment_refs);
        for (cid, pos) in point_refs {
            if !self.comment_spans.iter().any(|s| s.comment_id == cid) {
                let color = self.comment_color(&cid);
                self.comment_spans.push(ParaCommentSpan {
                    comment_id: cid,
                    utf16_start: pos,
                    utf16_end: pos,
                    author_color: color,
                    is_start_paragraph: true,
                });
            }
        }
    }

    fn walk_children(
        &mut self,
        children: &[OoxmlNode],
        depth: usize,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH {
            return;
        }
        let logical = self
            .mce
            .logical_children(children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            let Some(elem) = item.node.as_element() else {
                continue;
            };
            self.walk_element(elem, depth + 1, state, item.scope);
        }
    }

    fn walk_element(
        &mut self,
        elem: &Arc<OoxmlElement>,
        depth: usize,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
            return;
        }
        self.handle_comment_marker(elem);

        if let Some(rev_kind) = block_revision_kind(elem) {
            self.walk_revision_wrapper(elem, rev_kind, depth, state, scope);
            return;
        }
        if is_skipped_non_revision_inline(elem) {
            self.collect_comment_markers_only(elem, depth, scope);
            return;
        }
        let child_scope = scope.push_element(elem);
        if elem.kind == NodeKind::DeletedText
            || (elem.kind == NodeKind::Generic && elem.is_wml("delText"))
        {
            if state.allow_del_text {
                self.push_text_elem(elem, self.default_run_style, false, state, child_scope.as_ref());
            }
            return;
        }

        match elem.kind {
            NodeKind::BookmarkStart => self.record_bookmark_start(elem),
            NodeKind::BookmarkEnd => self.record_bookmark_end(elem),
            NodeKind::Hyperlink => {
                let resolved = resolve_hyperlink_target(self.pkg, self.part_id, elem);
                let next_link = resolved.as_ref().or(state.hyperlink);
                self.walk_children(
                    &elem.children,
                    depth,
                    InlineInheritedState {
                        hyperlink: next_link,
                        ..state
                    },
                    child_scope.as_ref(),
                );
            }
            NodeKind::ContentControl => self.walk_inline_sdt(elem, depth, state, child_scope.as_ref()),
            NodeKind::FldSimple => self.walk_fld_simple(elem, depth, state, child_scope.as_ref()),
            NodeKind::Run => self.walk_run(elem, depth, state, child_scope.as_ref()),
            NodeKind::Generic => self.walk_generic_inline(elem, depth, state, child_scope.as_ref()),
            _ => {}
        }
    }

    fn walk_revision_wrapper(
        &mut self,
        elem: &OoxmlElement,
        rev_kind: RevisionKind,
        depth: usize,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        let child_scope = scope.push_element(elem);
        let is_ins_like = matches!(rev_kind, RevisionKind::Insertion | RevisionKind::MoveTo);
        match self.mode {
            MarkupViewMode::NoMarkup => {
                if is_ins_like {
                    self.walk_children(
                        &elem.children,
                        depth,
                        InlineInheritedState {
                            active_rev: None,
                            allow_del_text: false,
                            ..state
                        },
                        child_scope.as_ref(),
                    );
                }
            }
            MarkupViewMode::SimpleMarkup => {
                let visible =
                    self.filter.show_insertions_deletions && rev_author_visible(elem, self.filter);
                if is_ins_like {
                    let start = self.utf16_cursor;
                    self.walk_children(
                        &elem.children,
                        depth,
                        InlineInheritedState {
                            active_rev: None,
                            allow_del_text: false,
                            ..state
                        },
                        child_scope.as_ref(),
                    );
                    if visible {
                        self.change_markers.push(ParaChangeMarker {
                            utf16_start: start,
                            utf16_end: self.utf16_cursor,
                            author_color: self.elem_author_color(elem),
                        });
                    }
                } else {
                    if visible {
                        self.change_markers.push(ParaChangeMarker {
                            utf16_start: self.utf16_cursor,
                            utf16_end: self.utf16_cursor,
                            author_color: self.elem_author_color(elem),
                        });
                    }
                    self.collect_comment_markers_only(elem, depth, scope);
                }
            }
            MarkupViewMode::Original => {
                if !is_ins_like {
                    self.walk_children(
                        &elem.children,
                        depth,
                        InlineInheritedState {
                            active_rev: None,
                            allow_del_text: true,
                            ..state
                        },
                        child_scope.as_ref(),
                    );
                }
            }
            MarkupViewMode::AllMarkup => {
                let visible =
                    self.filter.show_insertions_deletions && rev_author_visible(elem, self.filter);
                let author_color = self.elem_author_color(elem);
                if is_ins_like {
                    let effective = if visible {
                        Some(RevisionDecoration {
                            kind: rev_kind,
                            author_color,
                        })
                    } else {
                        state.active_rev
                    };
                    let start = self.utf16_cursor;
                    self.walk_children(
                        &elem.children,
                        depth,
                        InlineInheritedState {
                            active_rev: effective,
                            ..state
                        },
                        child_scope.as_ref(),
                    );
                    if visible {
                        self.change_markers.push(ParaChangeMarker {
                            utf16_start: start,
                            utf16_end: self.utf16_cursor,
                            author_color,
                        });
                    }
                } else if visible {
                    let dec = Some(RevisionDecoration {
                        kind: rev_kind,
                        author_color,
                    });
                    let start = self.utf16_cursor;
                    self.walk_children(
                        &elem.children,
                        depth,
                        InlineInheritedState {
                            active_rev: dec,
                            allow_del_text: true,
                            ..state
                        },
                        child_scope.as_ref(),
                    );
                    self.change_markers.push(ParaChangeMarker {
                        utf16_start: start,
                        utf16_end: self.utf16_cursor,
                        author_color,
                    });
                } else {
                    self.collect_comment_markers_only(elem, depth, scope);
                }
            }
        }
    }

    fn walk_generic_inline(
        &mut self,
        elem: &Arc<OoxmlElement>,
        depth: usize,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        if crate::omml::is_omml_root(elem) {
            self.push_math_token(elem, self.default_run_style, false, state.active_rev);
            return;
        }
        if elem.is_wml("drawing") {
            self.push_drawing_token(elem, self.default_run_style, false, state.active_rev);
            return;
        }
        if elem.is_wml("r") {
            self.walk_run(elem, depth, state, scope);
            return;
        }
        if elem.namespace == XmlNamespace::Wml
            && matches!(elem.local_name.as_ref(), "smartTag" | "customXml")
        {
            self.walk_children(&elem.children, depth, state, scope);
            return;
        }
        if elem.is_wml("dir") || elem.is_wml("bdo") {
            let next_dir = match elem.wml_attr("val") {
                Some("rtl") => Some(BidiOverrideDir::Rtl),
                Some("ltr") => Some(BidiOverrideDir::Ltr),
                _ => state.bidi_dir,
            };
            self.tokens.push(InlineToken::BidiControl {
                node_id: elem.id,
                utf16_offset: self.utf16_cursor,
                dir: next_dir.unwrap_or(BidiOverrideDir::Ltr),
                style: self.default_run_style.clone(),
            });
            self.walk_children(
                &elem.children,
                depth,
                InlineInheritedState {
                    bidi_dir: next_dir,
                    ..state
                },
                scope,
            );
        }
    }

    fn walk_inline_sdt(
        &mut self,
        sdt: &OoxmlElement,
        depth: usize,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        let meta = parse_sdt_metadata(sdt);
        let content = find_sdt_content(sdt);
        let fallback_text = content
            .map(|c| {
                let c_scope = scope.push_element(c);
                collect_plain_text_shallow(
                    c,
                    self.mode,
                    state.allow_del_text,
                    &self.mce,
                    c_scope.as_ref(),
                )
            })
            .unwrap_or_default();
        let has_picture = content.is_some_and(|c| {
            let c_scope = scope.push_element(c);
            sdt_content_has_drawing(c, &self.mce, c_scope.as_ref(), 0)
        });
        let ctrl_idx = if let Some(m) = meta
            && m.is_form_eligible
        {
            self.sdt_controls
                .push(m.to_control_box(&fallback_text, has_picture));
            Some(self.sdt_controls.len() - 1)
        } else {
            None
        };
        let start_u16 = self.utf16_cursor;
        if let Some(content) = content {
            let c_scope = scope.push_element(content);
            self.walk_children(&content.children, depth, state, c_scope.as_ref());
        }
        let end_u16 = self.utf16_cursor;
        if let Some(idx) = ctrl_idx {
            self.sdt_controls[idx].utf16_range = Some((start_u16, end_u16));
        }
    }

    fn walk_fld_simple(
        &mut self,
        elem: &OoxmlElement,
        depth: usize,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        let instr = elem.wml_attr("instr").unwrap_or("").to_owned();
        let start_utf16 = self.utf16_cursor;
        let saved_tokens = std::mem::take(&mut self.tokens);
        self.walk_children(&elem.children, depth, state, scope);
        let cached_tokens = std::mem::replace(&mut self.tokens, saved_tokens);
        let cached_utf16_len = self.utf16_cursor.saturating_sub(start_utf16);
        let style =
            first_token_style(&cached_tokens).unwrap_or_else(|| self.default_run_style.clone());
        self.tokens.push(InlineToken::FldSimple {
            node_id: elem.id,
            instr,
            cached_tokens,
            utf16_start: start_utf16,
            cached_utf16_len,
            style,
            hyperlink: state.hyperlink.cloned(),
            revision_decoration: state.active_rev,
        });
    }

    fn walk_run(
        &mut self,
        run: &OoxmlElement,
        depth: usize,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH {
            return;
        }
        let r_pr = find_wml_child(run, "rPr");
        let run_style =
            self.cascade
                .resolve_run_for_markup_mode(self.default_run_style, None, r_pr, self.mode);
        let vanish = run_style.is_vanish();

        let fmt_author = if self.collect_changes && self.filter.show_formatting {
            r_pr.and_then(|r| last_wml_child(r, "rPrChange"))
                .filter(|chg| rev_author_visible(chg, self.filter))
                .map(|chg| self.elem_author_color(chg))
        } else {
            None
        };
        let run_rev = if self.mode == MarkupViewMode::AllMarkup {
            state.active_rev.or_else(|| {
                fmt_author.map(|author_color| RevisionDecoration {
                    kind: RevisionKind::FormatChange,
                    author_color,
                })
            })
        } else {
            state.active_rev
        };
        let child_state = InlineInheritedState {
            active_rev: run_rev,
            ..state
        };

        let start_u16 = self.utf16_cursor;
        let logical = self
            .mce
            .logical_children(&run.children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            if let OoxmlNode::Element(ce) = item.node {
                self.walk_run_child(ce, depth, &run_style, vanish, child_state, item.scope);
            }
        }
        if let Some(author_color) = fmt_author {
            self.change_markers.push(ParaChangeMarker {
                utf16_start: start_u16,
                utf16_end: self.utf16_cursor,
                author_color,
            });
        }
    }

    fn walk_run_child(
        &mut self,
        ce: &Arc<OoxmlElement>,
        depth: usize,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH {
            return;
        }
        self.handle_comment_marker(ce);
        if is_skipped_non_revision_run_child(ce) {
            return;
        }
        if let Some(rev_kind) = block_revision_kind(ce) {
            if depth < MAX_INLINE_DEPTH {
                self.walk_revision_wrapper(ce, rev_kind, depth + 1, state, scope);
            }
            return;
        }
        let child_scope = scope.push_element(ce);
        match ce.kind {
            NodeKind::Text => {
                self.push_text_elem(ce, run_style, vanish, state, child_scope.as_ref());
            }
            NodeKind::DeletedText => {
                if state.allow_del_text {
                    self.push_text_elem(ce, run_style, vanish, state, child_scope.as_ref());
                }
            }
            NodeKind::Tab => self.push_tab_token(ce.id, run_style, vanish, state),
            NodeKind::HardBreak => self.push_break_token(ce, run_style, vanish, state.active_rev),
            NodeKind::Drawing => self.push_drawing_token(ce, run_style, vanish, state.active_rev),
            NodeKind::EmbeddedObject => {
                self.push_embedded_object_token(ce, run_style, vanish, state.active_rev);
            }
            NodeKind::Ruby => {
                self.push_ruby_token(ce, run_style, vanish, state, child_scope.as_ref());
            }
            NodeKind::NoteReference => self.push_note_ref_token(ce, run_style, vanish, state),
            NodeKind::NoteRef => self.push_note_ref_marker_token(ce, run_style, vanish, state),
            NodeKind::Separator => {
                self.push_note_separator_token(ce.id, false, run_style, vanish, state.active_rev);
            }
            NodeKind::ContinuationSeparator => {
                self.push_note_separator_token(ce.id, true, run_style, vanish, state.active_rev);
            }
            NodeKind::FldChar => self.push_fld_char_token(ce, run_style),
            NodeKind::InstrText => self.push_instr_text_token(ce, run_style),
            NodeKind::Generic => {
                self.walk_generic_run_child(ce, run_style, vanish, state, child_scope.as_ref());
            }
            _ => {}
        }
    }

    fn walk_generic_run_child(
        &mut self,
        ce: &Arc<OoxmlElement>,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        if ce.is_wml("t") {
            self.push_text_elem(ce, run_style, vanish, state, scope);
        } else if ce.is_wml("tab") {
            self.push_tab_token(ce.id, run_style, vanish, state);
        } else if ce.is_wml("br") || ce.is_wml("cr") {
            self.push_break_token(ce, run_style, vanish, state.active_rev);
        } else if ce.is_wml("delText") {
            if state.allow_del_text {
                self.push_text_elem(ce, run_style, vanish, state, scope);
            }
        } else if ce.is_wml("delInstrText") {
            if state.allow_del_text {
                self.push_instr_text_token(ce, run_style);
            }
        } else if ce.is_wml("noBreakHyphen") {
            self.push_no_break_hyphen_token(ce.id, run_style, vanish, state);
        } else if ce.is_wml("softHyphen") {
            self.push_soft_hyphen_token(ce.id, run_style, vanish, state);
        } else if ce.is_wml("sym") {
            self.push_sym_token(ce, run_style, vanish, state);
        } else if ce.is_wml("ptab") {
            self.push_ptab_token(ce, run_style, vanish, state);
        } else if ce.is_wml("fldChar") {
            self.push_fld_char_token(ce, run_style);
        } else if ce.is_wml("instrText") {
            self.push_instr_text_token(ce, run_style);
        } else if ce.is_wml("drawing")
            || (ce.namespace == XmlNamespace::W14 && ce.local_name.as_ref() == "contentPart")
        {
            self.push_drawing_token(ce, run_style, vanish, state.active_rev);
        } else if ce.is_wml("pict") {
            self.push_pict_token(ce, run_style, vanish, state.active_rev);
        } else if ce.is_wml("object") {
            self.push_embedded_object_token(ce, run_style, vanish, state.active_rev);
        } else if ce.is_wml("ruby") {
            self.push_ruby_token(ce, run_style, vanish, state, scope);
        } else if ce.is_wml("footnoteReference") || ce.is_wml("endnoteReference") {
            self.push_note_ref_token(ce, run_style, vanish, state);
        } else if ce.is_wml("footnoteRef") || ce.is_wml("endnoteRef") {
            self.push_note_ref_marker_token(ce, run_style, vanish, state);
        } else if ce.is_wml("separator") {
            self.push_note_separator_token(ce.id, false, run_style, vanish, state.active_rev);
        } else if ce.is_wml("continuationSeparator") {
            self.push_note_separator_token(ce.id, true, run_style, vanish, state.active_rev);
        } else if crate::omml::is_omml_root(ce) {
            self.push_math_token(ce, run_style, vanish, state.active_rev);
        }
    }

    fn push_no_break_hyphen_token(
        &mut self,
        node_id: NodeId,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::Text {
            node_id,
            text: "\u{2011}".to_owned(),
            utf16_start: start,
            utf16_len: 1,
            style: run_style.clone(),
            hyperlink: state.hyperlink.cloned(),
            vanish,
            bidi_dir: state.bidi_dir,
            revision_decoration: state.active_rev,
        });
    }

    fn push_soft_hyphen_token(
        &mut self,
        node_id: NodeId,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::SoftHyphen {
            node_id,
            utf16_start: start,
            style: run_style.clone(),
            vanish,
            revision_decoration: state.active_rev,
        });
    }

    fn push_sym_token(
        &mut self,
        ce: &OoxmlElement,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        let font_family = ce.wml_attr("font").map(Arc::from);
        let glyph_char = decode_symbol_elem(ce, font_family.as_deref());
        self.tokens.push(InlineToken::Symbol {
            node_id: ce.id,
            glyph_char,
            font_family,
            utf16_start: start,
            style: run_style.clone(),
            hyperlink: state.hyperlink.cloned(),
            vanish,
            revision_decoration: state.active_rev,
        });
    }

    fn push_ptab_token(
        &mut self,
        ce: &OoxmlElement,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::PositionalTab {
            node_id: ce.id,
            utf16_start: start,
            spec: PositionalTabSpec::from_wml_elem(ce),
            style: run_style.clone(),
            hyperlink: state.hyperlink.cloned(),
            vanish,
            revision_decoration: state.active_rev,
        });
    }

    fn push_text_elem(
        &mut self,
        elem: &OoxmlElement,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        let mut text = String::new();
        let logical = self
            .mce
            .logical_children(&elem.children, scope, 0, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            if let Some(t) = item.node.as_text() {
                text.push_str(&t.value);
            }
        }
        let utf16_len = text.encode_utf16().count() as u32;
        if utf16_len == 0 {
            return;
        }
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(utf16_len);
        self.tokens.push(InlineToken::Text {
            node_id: elem.id,
            text,
            utf16_start: start,
            utf16_len,
            style: run_style.clone(),
            hyperlink: state.hyperlink.cloned(),
            vanish,
            bidi_dir: state.bidi_dir,
            revision_decoration: state.active_rev,
        });
    }

    fn push_tab_token(
        &mut self,
        node_id: NodeId,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::Tab {
            node_id,
            utf16_start: start,
            style: run_style.clone(),
            hyperlink: state.hyperlink.cloned(),
            vanish,
            revision_decoration: state.active_rev,
        });
    }

    fn push_break_token(
        &mut self,
        ce: &OoxmlElement,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    ) {
        let kind = if ce.local_name.as_ref() != "cr" {
            match ce.wml_attr("type") {
                Some("page") => InlineBreakKind::Page,
                Some("column") => InlineBreakKind::Column,
                _ => InlineBreakKind::Line,
            }
        } else {
            InlineBreakKind::Line
        };
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::Break {
            node_id: ce.id,
            kind,
            utf16_start: start,
            style: run_style.clone(),
            vanish,
            revision_decoration,
        });
    }

    fn push_drawing_token(
        &mut self,
        ce: &Arc<OoxmlElement>,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    ) {
        let is_anchored = ce
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.kind == NodeKind::AnchoredDrawing || c.local_name.as_ref() == "anchor");
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::Drawing {
            node_id: ce.id,
            element: Arc::clone(ce),
            is_anchored,
            utf16_start: start,
            style: run_style.clone(),
            vanish,
            revision_decoration,
        });
    }

    fn push_pict_token(
        &mut self,
        ce: &Arc<OoxmlElement>,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    ) {
        let is_anchored = pict_has_absolute_shape(ce);
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::Drawing {
            node_id: ce.id,
            element: Arc::clone(ce),
            is_anchored,
            utf16_start: start,
            style: run_style.clone(),
            vanish,
            revision_decoration,
        });
    }

    fn push_embedded_object_token(
        &mut self,
        ce: &Arc<OoxmlElement>,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::EmbeddedObject {
            node_id: ce.id,
            element: Arc::clone(ce),
            utf16_start: start,
            style: run_style.clone(),
            vanish,
            revision_decoration,
        });
    }

    fn push_math_token(
        &mut self,
        ce: &Arc<OoxmlElement>,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    ) {
        let is_display = ce.local_name.as_ref() == "oMathPara";
        self.tokens.push(InlineToken::Math {
            node_id: ce.id,
            element: Arc::clone(ce),
            is_display,
            utf16_start: self.utf16_cursor,
            style: run_style.clone(),
            vanish,
            revision_decoration,
        });
    }

    fn push_ruby_token(
        &mut self,
        ce: &Arc<OoxmlElement>,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        let data = self.extract_ruby_walk_data(ce, run_style, state, scope);
        self.tokens.push(InlineToken::Ruby {
            node_id: ce.id,
            data: Arc::new(data),
            utf16_start: start,
            style: run_style.clone(),
            vanish,
            revision_decoration: state.active_rev,
        });
    }

    fn extract_ruby_walk_data(
        &self,
        ruby: &OoxmlElement,
        base_style: &ResolvedRunStyle,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
    ) -> RubyWalkData {
        let mut align = RubyAlign::Center;
        let mut hps_pt = None;
        let mut hps_raise_pt = None;
        let mut hps_base_pt = None;
        let mut lid = None;
        let mut rt_elem = None;
        let mut base_elem = None;

        let logical = self.mce.logical_children(&ruby.children, scope, 0, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            let Some(child) = item.node.as_element() else {
                continue;
            };
            if child.kind == NodeKind::RubyProperties || child.is_wml("rubyPr") {
                parse_ruby_pr_elem(
                    child,
                    &mut align,
                    &mut hps_pt,
                    &mut hps_raise_pt,
                    &mut hps_base_pt,
                    &mut lid,
                );
            } else if child.kind == NodeKind::RubyText || child.is_wml("rt") {
                rt_elem = Some((child, item.scope));
            } else if child.kind == NodeKind::RubyBase || child.is_wml("rubyBase") {
                base_elem = Some((child, item.scope));
            }
        }

        let rt_runs = rt_elem
            .map(|(el, sc)| self.collect_ruby_content_runs(el, base_style, hps_pt, state, sc, 0))
            .unwrap_or_default();
        let base_runs = base_elem
            .map(|(el, sc)| {
                self.collect_ruby_content_runs(el, base_style, hps_base_pt, state, sc, 0)
            })
            .unwrap_or_default();

        RubyWalkData {
            align,
            hps_pt,
            hps_raise_pt,
            hps_base_pt,
            lid,
            rt_runs,
            base_runs,
        }
    }

    fn collect_ruby_content_runs(
        &self,
        container: &OoxmlElement,
        parent_style: &ResolvedRunStyle,
        fallback_size_pt: Option<f32>,
        state: InlineInheritedState<'_>,
        scope: &MceScope,
        depth: usize,
    ) -> Vec<RubyRunPart> {
        let mut out = Vec::new();
        if depth > MAX_INLINE_DEPTH {
            return out;
        }
        let logical = self
            .mce
            .logical_children(&container.children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            let Some(ce) = item.node.as_element() else {
                continue;
            };
            if let Some(rev_kind) = block_revision_kind(ce) {
                let is_ins_like = matches!(rev_kind, RevisionKind::Insertion | RevisionKind::MoveTo);
                let (allow, next_rev, allow_del) = match self.mode {
                    MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => {
                        (is_ins_like, None, false)
                    }
                    MarkupViewMode::Original => (!is_ins_like, None, true),
                    MarkupViewMode::AllMarkup => {
                        let visible = self.filter.show_insertions_deletions
                            && rev_author_visible(ce, self.filter);
                        let dec = visible.then(|| RevisionDecoration {
                            kind: rev_kind,
                            author_color: self.elem_author_color(ce),
                        });
                        (true, dec, !is_ins_like)
                    }
                };
                if allow {
                    let rev_state = InlineInheritedState {
                        active_rev: next_rev.or(state.active_rev),
                        allow_del_text: state.allow_del_text || allow_del,
                        ..state
                    };
                    let child_scope = item.scope.push_element(ce);
                    out.extend(self.collect_ruby_content_runs(
                        ce,
                        parent_style,
                        fallback_size_pt,
                        rev_state,
                        child_scope.as_ref(),
                        depth + 1,
                    ));
                }
                continue;
            }
            if ce.kind == NodeKind::Run || ce.is_wml("r") {
                let r_pr = find_wml_child(ce, "rPr");
                let mut resolved = self
                    .cascade
                    .resolve_run_for_markup_mode(parent_style, None, r_pr, self.mode);
                let has_explicit_sz =
                    r_pr.is_some_and(|r| find_wml_child(r, "sz").is_some());
                if !has_explicit_sz && let Some(sz) = fallback_size_pt {
                    resolved.font_size_pt = sz;
                }
                let text = collect_plain_text_shallow(
                    ce,
                    self.mode,
                    state.allow_del_text,
                    &self.mce,
                    item.scope,
                );
                if !text.is_empty() && !resolved.is_vanish() {
                    out.push(RubyRunPart {
                        text,
                        style: resolved,
                        revision_decoration: state.active_rev,
                    });
                }
            }
        }
        out
    }

    fn push_note_ref_token(
        &mut self,
        ce: &OoxmlElement,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
    ) {
        let is_footnote = ce.local_name.as_ref() == "footnoteReference";
        let custom_mark_follows = ce.wml_attr("customMarkFollows").is_some_and(on_off_is_true);
        let note_id = ce
            .wml_attr("id")
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(0);
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::NoteReference {
            node_id: ce.id,
            note_id,
            is_footnote,
            custom_mark_follows,
            is_note_ref_marker: false,
            utf16_start: start,
            utf16_len: 1,
            style: run_style.clone(),
            hyperlink: state.hyperlink.cloned(),
            vanish,
            revision_decoration: state.active_rev,
        });
    }

    fn push_note_ref_marker_token(
        &mut self,
        ce: &OoxmlElement,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        state: InlineInheritedState<'_>,
    ) {
        let is_footnote = ce.local_name.as_ref() == "footnoteRef";
        self.tokens.push(InlineToken::NoteReference {
            node_id: ce.id,
            note_id: 0,
            is_footnote,
            custom_mark_follows: false,
            is_note_ref_marker: true,
            utf16_start: self.utf16_cursor,
            utf16_len: 0,
            style: run_style.clone(),
            hyperlink: state.hyperlink.cloned(),
            vanish,
            revision_decoration: state.active_rev,
        });
    }

    fn push_note_separator_token(
        &mut self,
        node_id: NodeId,
        is_continuation: bool,
        run_style: &ResolvedRunStyle,
        vanish: bool,
        revision_decoration: Option<RevisionDecoration>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        self.tokens.push(InlineToken::NoteSeparator {
            node_id,
            is_continuation,
            utf16_start: start,
            style: run_style.clone(),
            vanish,
            revision_decoration,
        });
    }

    fn push_fld_char_token(&mut self, ce: &OoxmlElement, run_style: &ResolvedRunStyle) {
        let Some(kind) = ce.wml_attr("fldCharType").and_then(|t| match t {
            "begin" => Some(FldCharKind::Begin),
            "separate" => Some(FldCharKind::Separate),
            "end" => Some(FldCharKind::End),
            _ => None,
        }) else {
            return;
        };
        let legacy_form = if kind == FldCharKind::Begin {
            parse_legacy_ff_data(ce)
        } else {
            None
        };
        if let Some(ref lf) = legacy_form {
            self.sdt_controls.push(lf.to_control_box());
        }
        self.tokens.push(InlineToken::FldChar {
            node_id: ce.id,
            kind,
            utf16_offset: self.utf16_cursor,
            legacy_form,
            style: run_style.clone(),
        });
    }

    fn push_instr_text_token(&mut self, ce: &OoxmlElement, run_style: &ResolvedRunStyle) {
        let mut text = String::new();
        for child in &ce.children {
            if let Some(t) = child.as_text() {
                text.push_str(&t.value);
            }
        }
        self.tokens.push(InlineToken::InstrText {
            text,
            style: run_style.clone(),
        });
    }

    fn record_bookmark_start(&mut self, elem: &OoxmlElement) {
        if let (Some(id), Some(name)) = (elem.wml_attr("id"), elem.wml_attr("name")) {
            self.id_to_bookmark_name
                .insert(id.to_owned(), name.to_owned());
            self.open_bookmarks.insert(id.to_owned(), self.utf16_cursor);
            self.bookmark_start_ids
                .push((id.to_owned(), name.to_owned()));
            self.tokens.push(InlineToken::BookmarkStart {
                id: id.to_owned(),
                name: name.to_owned(),
                utf16_offset: self.utf16_cursor,
            });
        }
    }

    fn record_bookmark_end(&mut self, elem: &OoxmlElement) {
        if let Some(id) = elem.wml_attr("id") {
            if let Some(start) = self.open_bookmarks.remove(id)
                && let Some(name) = self.id_to_bookmark_name.get(id)
            {
                self.bookmark_spans
                    .push((name.clone(), start, self.utf16_cursor));
            }
            self.bookmark_end_ids.push(id.to_owned());
            self.tokens.push(InlineToken::BookmarkEnd {
                id: id.to_owned(),
                utf16_offset: self.utf16_cursor,
            });
        }
    }
}

fn first_token_style(tokens: &[InlineToken]) -> Option<ResolvedRunStyle> {
    tokens.iter().find_map(|tok| match tok {
        InlineToken::Text { style, .. }
        | InlineToken::Tab { style, .. }
        | InlineToken::PositionalTab { style, .. }
        | InlineToken::Break { style, .. }
        | InlineToken::SoftHyphen { style, .. }
        | InlineToken::Symbol { style, .. } => Some(style.clone()),
        _ => None,
    })
}

fn decode_symbol_elem(ce: &OoxmlElement, font_family: Option<&str>) -> char {
    let raw_char = ce
        .wml_attr("char")
        .and_then(|hex| u32::from_str_radix(hex.trim(), 16).ok())
        .and_then(char::from_u32)
        .unwrap_or('(');
    if let Some(enc) = font_family.and_then(detect_symbol_encoding) {
        remap_symbol_char(enc, raw_char)
    } else {
        raw_char
    }
}

fn parse_ruby_pr_elem(
    ruby_pr: &OoxmlElement,
    align: &mut RubyAlign,
    hps_pt: &mut Option<f32>,
    hps_raise_pt: &mut Option<f32>,
    hps_base_pt: &mut Option<f32>,
    lid: &mut Option<Arc<str>>,
) {
    for child in &ruby_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        let Some(val) = ce.wml_attr("val") else {
            continue;
        };
        match ce.local_name.as_ref() {
            "rubyAlign" => {
                if let Some(parsed) = RubyAlign::from_wml(val) {
                    *align = parsed;
                }
            }
            "hps" => {
                if let Ok(hp) = val.trim().parse::<u32>()
                    && hp > 0
                {
                    *hps_pt = Some(HalfPoints(hp.min(3276)).to_points().value() as f32);
                }
            }
            "hpsRaise" => {
                if let Ok(hp) = val.trim().parse::<u32>() {
                    *hps_raise_pt = Some(HalfPoints(hp.min(3276)).to_points().value() as f32);
                }
            }
            "hpsBaseText" => {
                if let Ok(hp) = val.trim().parse::<u32>()
                    && hp > 0
                {
                    *hps_base_pt = Some(HalfPoints(hp.min(3276)).to_points().value() as f32);
                }
            }
            "lid" if !val.trim().is_empty() => {
                *lid = Some(Arc::from(val.trim()));
            }
            _ => {}
        }
    }
}

fn resolve_hyperlink_target(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
) -> Option<Arc<str>> {
    if let Some(anchor) = elem.wml_attr("anchor").filter(|s| !s.trim().is_empty()) {
        return Some(Arc::from(format!("#{anchor}")));
    }
    let rel_id = elem.attr(&XmlNamespace::Rels, "id")?;
    for rel in pkg.relationships().for_owner(Some(part_id)) {
        if rel.id == rel_id && rel.rel_type == REL_TYPE_HYPERLINK {
            if rel.target_mode == TargetMode::External {
                return sanitize_hyperlink_url(&rel.raw_target).map(|u| Arc::from(u.as_str()));
            }
            if let Some(resolved) = &rel.resolved_target {
                return Some(Arc::from(resolved.as_str()));
            }
        }
    }
    None
}

fn is_skipped_non_revision_inline(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties | NodeKind::RunProperties | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
}

fn is_skipped_non_revision_run_child(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RunProperties | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
}

fn find_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml(local))
        .map(Arc::as_ref)
}

fn find_wml_val<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    find_wml_child(elem, local).and_then(|c| c.wml_attr("val"))
}

fn on_off_is_true(raw: &str) -> bool {
    !matches!(raw.trim(), "0" | "false" | "off")
}

/// Returns `true` for Unicode bidirectional formatting control characters (`ALM`, `LRM`, `RLM`,
/// embeddings, overrides, and isolates).
pub(crate) const fn is_bidi_control_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn pict_has_absolute_shape(pict: &OoxmlElement) -> bool {
    pict.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|el| {
            matches!(
                el.local_name.as_ref(),
                "shape" | "rect" | "roundrect" | "oval" | "line" | "polyline" | "arc" | "curve" | "group"
            )
        })
        .any(|shape| {
            shape
                .attributes
                .iter()
                .find(|a| a.local_name.as_ref() == "style")
                .is_some_and(|a| {
                    a.value.split(';').any(|decl| {
                        decl.split_once(':').is_some_and(|(k, v)| {
                            k.trim().eq_ignore_ascii_case("position")
                                && v.trim().eq_ignore_ascii_case("absolute")
                        })
                    })
                })
        })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits, RevisionKind};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
        OPC_RELS_NS, OoxmlNode, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, WML_NS,
        project_paragraph_for_markup_mode, write_zip_deterministic,
    };

    use super::{
        InlineToken, MarkupCatalog, MarkupWalkOptions, StoryBlock, find_wml_child,
        walk_paragraph_inlines_for_mode, walk_story_blocks_for_mode,
    };
    use crate::cascade::StyleCascade;
    use crate::compat::CompatibilityProfile;
    use crate::theme::ThemeCatalog;

    fn build_walker_pkg(doc_xml: &str) -> OoxmlPackage {
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
        ])
        .expect("zip");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("pkg")
            .0
    }

    #[test]
    fn walk_paragraph_inlines_for_mode_aligns_with_store_projection_and_filters() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:commentRangeStart w:id="7"/>
                <w:r><w:t>😀</w:t><w:tab/></w:r>
                <w:ins w:id="1" w:author="Alice"><w:r><w:t xml:space="preserve">new </w:t></w:r></w:ins>
                <w:del w:id="2" w:author="Bob"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del>
                <w:moveFrom w:id="3" w:author="Bob"><w:r><w:delText>mv0</w:delText></w:r></w:moveFrom>
                <w:moveTo w:id="4" w:author="Alice"><w:r><w:t>mv1</w:t><w:br/></w:r></w:moveTo>
                <w:commentRangeEnd w:id="7"/>
                <w:r><w:rPr><w:b/><w:rPrChange w:id="5" w:author="Alice"><w:rPr/></w:rPrChange></w:rPr><w:t>fmt</w:t></w:r>
            </w:p></w:body></w:document>"#
        );
        let pkg = build_walker_pkg(&doc);
        let theme = ThemeCatalog::from_package(&pkg);
        let compat = CompatibilityProfile::from_package(&pkg);
        let cascade = StyleCascade::from_package(&pkg, &theme, &compat);
        let body = pkg
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .expect("body");
        let para = find_wml_child(body, "p").expect("p");
        let para_style = cascade.resolve_paragraph(None, None, None);

        let filters = [
            MarkupFilter::default(),
            MarkupFilter {
                hidden_authors: BTreeSet::from(["Bob".to_owned()]),
                ..Default::default()
            },
            MarkupFilter {
                show_insertions_deletions: false,
                ..Default::default()
            },
            MarkupFilter {
                show_formatting: false,
                show_comments: false,
                ..Default::default()
            },
        ];

        for mode in [
            MarkupViewMode::NoMarkup,
            MarkupViewMode::SimpleMarkup,
            MarkupViewMode::AllMarkup,
            MarkupViewMode::Original,
        ] {
            let catalog = MarkupCatalog::from_package_for_mode(&pkg, mode);
            let (blocks, _) =
                walk_story_blocks_for_mode(pkg.main_part_id(), body, mode, &filters[0]);
            assert_eq!(blocks.len(), 1);
            for filter in &filters {
                let mut open_comments = Vec::new();
                let walked = walk_paragraph_inlines_for_mode(
                    &pkg,
                    pkg.main_part_id(),
                    &cascade,
                    &para_style,
                    para,
                    MarkupWalkOptions {
                        mode,
                        filter,
                        catalog: Some(&catalog),
                        enclosing_block_rev: None,
                        block_allow_del_text: false,
                    },
                    &mut open_comments,
                );
                let projected = project_paragraph_for_markup_mode(para, mode, filter);
                assert_eq!(
                    walked.total_utf16_len as usize,
                    projected.text.encode_utf16().count(),
                    "UTF-16 length mismatch in {mode:?} / {filter:?}"
                );
                if mode == MarkupViewMode::AllMarkup {
                    let has_ins = walked.tokens.iter().any(|t| {
                        matches!(
                            t,
                            InlineToken::Text {
                                revision_decoration: Some(dec),
                                ..
                            } if dec.kind == RevisionKind::Insertion
                        )
                    });
                    assert_eq!(
                        has_ins,
                        filter.show_insertions_deletions && filter.is_author_visible("Alice")
                    );
                }
            }
        }
    }

    #[test]
    fn walk_paragraph_inlines_caps_nested_run_revision_depth_at_max_inline_depth() {
        let nesting_pairs = super::MAX_INLINE_DEPTH + 8;
        let mut nested = String::from("<w:r><w:t>too_deep</w:t></w:r>");
        for idx in 0..nesting_pairs {
            nested = format!(r#"<w:r><w:ins w:id="{idx}" w:author="Alice">{nested}</w:ins></w:r>"#);
        }
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:r><w:t>top</w:t></w:r>
                {nested}
                <w:r><w:t>after</w:t></w:r>
            </w:p></w:body></w:document>"#
        );
        let pkg = build_walker_pkg(&doc);
        let theme = ThemeCatalog::from_package(&pkg);
        let compat = CompatibilityProfile::from_package(&pkg);
        let cascade = StyleCascade::from_package(&pkg, &theme, &compat);
        let body = pkg
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .expect("body");
        let para = find_wml_child(body, "p").expect("p");
        let para_style = cascade.resolve_paragraph(None, None, None);
        let filter = MarkupFilter::default();

        for mode in [
            MarkupViewMode::NoMarkup,
            MarkupViewMode::SimpleMarkup,
            MarkupViewMode::AllMarkup,
            MarkupViewMode::Original,
        ] {
            let catalog = MarkupCatalog::from_package_for_mode(&pkg, mode);
            let mut open_comments = Vec::new();
            let walked = walk_paragraph_inlines_for_mode(
                &pkg,
                pkg.main_part_id(),
                &cascade,
                &para_style,
                para,
                MarkupWalkOptions {
                    mode,
                    filter: &filter,
                    catalog: Some(&catalog),
                    enclosing_block_rev: None,
                    block_allow_del_text: false,
                },
                &mut open_comments,
            );
            let combined: String = walked
                .tokens
                .iter()
                .filter_map(|t| match t {
                    InlineToken::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            assert!(combined.contains("top"), "missing prefix in {mode:?}");
            assert!(combined.contains("after"), "missing suffix in {mode:?}");
            assert!(
                !combined.contains("too_deep"),
                "depth cap failed to truncate nested <w:r><w:ins> in {mode:?}"
            );
        }
    }

    #[test]
    fn original_mode_preserves_paragraph_embedded_sect_pr_with_ppr_change_and_detects_mark_rpr_change()
     {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr>
                        <w:jc w:val="right"/>
                        <w:rPr><w:b/><w:rPrChange w:id="2" w:author="Bob"><w:rPr/></w:rPrChange></w:rPr>
                        <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
                        <w:pPrChange w:id="1" w:author="Alice">
                            <w:pPr><w:jc w:val="left"/></w:pPr>
                        </w:pPrChange>
                    </w:pPr>
                    <w:r><w:t>Section 1</w:t></w:r>
                </w:p>
                <w:p><w:r><w:t>Section 2</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="15840" w:h="12240"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = build_walker_pkg(&doc);
        let body = pkg
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .expect("body");
        let filter = MarkupFilter::default();

        for mode in [
            MarkupViewMode::NoMarkup,
            MarkupViewMode::SimpleMarkup,
            MarkupViewMode::AllMarkup,
            MarkupViewMode::Original,
        ] {
            let (blocks, trailing_sect_pr) =
                walk_story_blocks_for_mode(pkg.main_part_id(), body, mode, &filter);
            assert_eq!(blocks.len(), 2);
            assert!(trailing_sect_pr.is_some());
            let StoryBlock::Paragraph(sp0) = &blocks[0] else {
                panic!("expected first block paragraph");
            };
            assert!(
                sp0.sect_pr.is_some(),
                "paragraph-embedded sectPr must survive in {mode:?}"
            );
        }

        // Also verify <w:pPr><w:rPr><w:rPrChange> without <w:pPrChange> triggers mark change bar.
        let rpr_only_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:pPr><w:rPr><w:b/><w:rPrChange w:id="2" w:author="Bob"><w:rPr/></w:rPrChange></w:rPr></w:pPr>
                <w:r><w:t>Mark fmt</w:t></w:r>
            </w:p></w:body></w:document>"#
        );
        let rpr_pkg = build_walker_pkg(&rpr_only_doc);
        let rpr_body = rpr_pkg
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .expect("body");
        let para = find_wml_child(rpr_body, "p").expect("p");
        let theme = ThemeCatalog::from_package(&rpr_pkg);
        let compat = CompatibilityProfile::from_package(&rpr_pkg);
        let cascade = StyleCascade::from_package(&rpr_pkg, &theme, &compat);
        let para_style = cascade.resolve_paragraph(None, None, None);
        let catalog = MarkupCatalog::from_package_for_mode(&rpr_pkg, MarkupViewMode::AllMarkup);

        for mode in [MarkupViewMode::AllMarkup, MarkupViewMode::SimpleMarkup] {
            let mut open = Vec::new();
            let walked = walk_paragraph_inlines_for_mode(
                &rpr_pkg,
                rpr_pkg.main_part_id(),
                &cascade,
                &para_style,
                para,
                MarkupWalkOptions {
                    mode,
                    filter: &filter,
                    catalog: Some(&catalog),
                    enclosing_block_rev: None,
                    block_allow_del_text: false,
                },
                &mut open,
            );
            assert!(
                walked.ppr_change_author.is_some(),
                "expected bar in {mode:?}"
            );
        }
        let hide_fmt = MarkupFilter {
            show_formatting: false,
            ..Default::default()
        };
        let mut open = Vec::new();
        let walked_hidden = walk_paragraph_inlines_for_mode(
            &rpr_pkg,
            rpr_pkg.main_part_id(),
            &cascade,
            &para_style,
            para,
            MarkupWalkOptions {
                mode: MarkupViewMode::AllMarkup,
                filter: &hide_fmt,
                catalog: Some(&catalog),
                enclosing_block_rev: None,
                block_allow_del_text: false,
            },
            &mut open,
        );
        assert_eq!(walked_hidden.ppr_change_author, None);
    }

    #[test]
    fn walker_handles_alternate_content_sdt_hyperlinks_moves_and_special_inlines() {
        let mc_ns = rocx_store::MC_NS;
        let w14_ns = rocx_store::W14_NS;
        let wps_ns = rocx_store::WPS_NS;
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{mc_ns}" xmlns:w14="{w14_ns}" xmlns:wps="{wps_ns}" xmlns:unknownNs="urn:example:unsupported"><w:body>
                <w:p>
                    <w:hyperlink w:anchor="BmTarget"><w:r><w:t>GoBm</w:t></w:r></w:hyperlink>
                    <w:sdt><w:sdtPr><w14:checkbox><w14:checked w14:val="1"/></w14:checkbox></w:sdtPr><w:sdtContent><w:r><w:t>☑</w:t></w:r></w:sdtContent></w:sdt>
                    <w:fldSimple w:instr="DATE"><w:r><w:t>2026</w:t></w:r></w:fldSimple>
                    <w:r><w:fldChar w:fldCharType="begin"/><w:instrText>PAGE</w:instrText><w:fldChar w:fldCharType="separate"/><w:t>1</w:t><w:fldChar w:fldCharType="end"/></w:r>
                    <mc:AlternateContent><mc:Choice Requires="wps"><w:r><w:t>Choice</w:t></w:r></mc:Choice><mc:Fallback><w:r><w:t>Fallback</w:t></w:r></mc:Fallback></mc:AlternateContent>
                    <mc:AlternateContent><mc:Choice Requires="unknownNs"><w:r><w:t>HiddenChoice</w:t></w:r></mc:Choice><mc:Fallback><w:r><w:t>AltUsed</w:t></w:r></mc:Fallback></mc:AlternateContent>
                    <w:moveFrom w:id="20" w:author="Alice"><w:r><w:t>MovedOut</w:t></w:r></w:moveFrom>
                    <w:moveTo w:id="21" w:author="Alice"><w:r><w:t>MovedIn</w:t></w:r></w:moveTo>
                    <w:r><w:noBreakHyphen/><w:softHyphen/><w:sym w:font="Symbol" w:char="F061"/></w:r>
                </w:p>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = crate::tests::bundled_measurer();
        for mode in [
            MarkupViewMode::NoMarkup,
            MarkupViewMode::AllMarkup,
            MarkupViewMode::Original,
        ] {
            let layout = crate::line_break::layout_document_full(
                &pkg,
                &measurer,
                None,
                &crate::line_break::LayoutOptions {
                    markup_mode: mode,
                    ..crate::line_break::LayoutOptions::default()
                },
            )
            .expect("walk layout");
            assert!(!layout.pages.is_empty());
        }
        let body = pkg.main_part().root.as_ref();
        let para_el = body
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .and_then(|b| {
                b.children
                    .iter()
                    .filter_map(rocx_store::OoxmlNode::as_element)
                    .find(|e| e.is_wml("p"))
            })
            .expect("paragraph");
        let theme = crate::theme::ThemeCatalog::default();
        let compat = crate::compat::CompatibilityProfile::default();
        let cascade = crate::cascade::StyleCascade::from_package(&pkg, &theme, &compat);
        let para_style = cascade.resolve_paragraph(None, None, None);
        let walked = super::walk_paragraph_inlines(
            &pkg,
            pkg.main_part_id(),
            &cascade,
            &para_style,
            para_el,
        );
        let texts: String = walked
            .tokens
            .iter()
            .filter_map(|tok| match tok {
                super::InlineToken::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(texts.contains("Choice"), "expected Choice in {texts:?}");
        assert!(!texts.contains("Fallback"), "unexpected Fallback in {texts:?}");
        assert!(!texts.contains("HiddenChoice"), "unexpected HiddenChoice in {texts:?}");
        assert!(texts.contains("AltUsed"), "expected AltUsed in {texts:?}");
    }

    fn build_pkg_with_subdoc_rels(body_xml: &str, rels: &[(&str, &str)]) -> rocx_store::OoxmlPackage {
        use rocx_contracts::ResourceLimits;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
            OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_STYLES, REL_TYPE_SUBDOCUMENT, write_zip_deterministic,
        };
        let rels_ns = rocx_store::RELS_NS;
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let mut doc_rel_entries = format!(
            r#"<Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>"#
        );
        for (id, target) in rels {
            doc_rel_entries.push_str(&format!(
                r#"<Relationship Id="{id}" Type="{REL_TYPE_SUBDOCUMENT}" Target="{target}" TargetMode="External"/>"#
            ));
        }
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}">{doc_rel_entries}</Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{rels_ns}"><w:body>{body_xml}</w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
        ])
        .expect("zip");
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
        pkg
    }

    #[test]
    fn walker_handles_word_authored_paragraph_subdoc_mixed_and_legacy_bare() {
        use super::{StoryBlock, walk_story_blocks_with_package_for_mode};
        use crate::model::BlockBox;
        use rocx_store::NodeKind;

        let pkg = build_pkg_with_subdoc_rels(
            r#"
            <w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:subDoc r:id="rId10"/></w:p>
            <w:p><w:r><w:t>Lead</w:t></w:r><w:subDoc r:id="rId11"/></w:p>
            <w:subDoc r:id="rId12"/>
            <w:p><w:pPr><w:sectPr/></w:pPr><w:subDoc r:id="rId13"/></w:p>
            <w:p><w:r><w:t>After</w:t></w:r></w:p>
            <w:sectPr/>
            "#,
            &[
                ("rId10", "chapters/ch1.docx"),
                ("rId11", "chapters/ch2.docx"),
                ("rId12", "chapters/ch3.docx"),
                ("rId13", "chapters/ch4.docx"),
            ],
        );
        let body = pkg
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::Body)
            .expect("body");
        let (blocks, trailing_sect_pr) = walk_story_blocks_with_package_for_mode(
            &pkg,
            pkg.main_part_id(),
            body,
            MarkupViewMode::NoMarkup,
            &MarkupFilter::default(),
        );
        assert!(trailing_sect_pr.is_some());
        // Expect:
        // 0: SubDocument(rId10, chapters/ch1.docx)  [subDoc-only <w:p> without sectPr]
        // 1: Paragraph("Lead")
        // 2: SubDocument(rId11, chapters/ch2.docx)  [mixed <w:p>]
        // 3: SubDocument(rId12, chapters/ch3.docx)  [bare <w:subDoc>]
        // 4: SubDocument(rId13, chapters/ch4.docx)  [subDoc-only <w:p> with sectPr]
        // 5: Paragraph(sect_pr = Some(...))         [preserves section break]
        // 6: Paragraph("After")
        assert_eq!(blocks.len(), 7);
        assert!(matches!(
            &blocks[0],
            StoryBlock::SubDocument { rel_id, target_path, .. }
                if rel_id == "rId10" && target_path == "chapters/ch1.docx"
        ));
        assert!(matches!(&blocks[1], StoryBlock::Paragraph(_)));
        assert!(matches!(
            &blocks[2],
            StoryBlock::SubDocument { rel_id, target_path, .. }
                if rel_id == "rId11" && target_path == "chapters/ch2.docx"
        ));
        assert!(matches!(
            &blocks[3],
            StoryBlock::SubDocument { rel_id, target_path, .. }
                if rel_id == "rId12" && target_path == "chapters/ch3.docx"
        ));
        assert!(matches!(
            &blocks[4],
            StoryBlock::SubDocument { rel_id, target_path, .. }
                if rel_id == "rId13" && target_path == "chapters/ch4.docx"
        ));
        assert!(matches!(&blocks[5], StoryBlock::Paragraph(sp) if sp.sect_pr.is_some()));
        assert!(matches!(&blocks[6], StoryBlock::Paragraph(_)));

        // Full layout also produces SubDocumentBox cards for all 4 subdocs.
        let measurer = crate::tests::bundled_measurer();
        let layout = crate::line_break::layout_document_full(
            &pkg,
            &measurer,
            None,
            &crate::line_break::LayoutOptions::default(),
        )
        .expect("layout");
        let subdoc_targets: Vec<String> = layout
            .pages
            .iter()
            .flat_map(|p| p.columns.iter())
            .flat_map(|c| c.blocks.iter())
            .filter_map(|b| match b {
                BlockBox::SubDocument(sd) => Some(sd.target_path.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            subdoc_targets,
            vec![
                "chapters/ch1.docx",
                "chapters/ch2.docx",
                "chapters/ch3.docx",
                "chapters/ch4.docx",
            ]
        );
    }

    #[test]
    fn walker_unwraps_process_content_and_nested_alternate_content_losslessly() {
        let mc_ns = rocx_store::MC_NS;
        let wps_ns = rocx_store::WPS_NS;
        let w14_ns = rocx_store::W14_NS;
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{mc_ns}" xmlns:wps="{wps_ns}" xmlns:w14="{w14_ns}"
              xmlns:ext="urn:example:ext" xmlns:qual="urn:example:qual"
              mc:Ignorable="ext qual" mc:ProcessContent="ext:* qual:keep">
              <w:body>
                <ext:blockWrap>
                  <w:p>
                    <ext:inlineWrap><w:r><w:t>Wild</w:t></w:r></ext:inlineWrap>
                    <qual:keep><w:r><w:t>Qual</w:t></w:r></qual:keep>
                    <qual:drop><w:r><w:t>Dropped</w:t></w:r></qual:drop>
                    <mc:AlternateContent>
                      <mc:Choice Requires="qual"><w:r><w:t>Bad1</w:t></w:r></mc:Choice>
                      <mc:Choice Requires="wps w14">
                        <mc:AlternateContent>
                          <mc:Choice Requires="qual"><w:r><w:t>Bad2</w:t></w:r></mc:Choice>
                          <mc:Fallback><w:r><w:t>NestedOk</w:t></w:r></mc:Fallback>
                        </mc:AlternateContent>
                      </mc:Choice>
                      <mc:Fallback><w:r><w:t>OuterFb</w:t></w:r></mc:Fallback>
                    </mc:AlternateContent>
                  </w:p>
                </ext:blockWrap>
                <qual:dropBlock><w:p><w:r><w:t>SkippedBlock</w:t></w:r></w:p></qual:dropBlock>
              </w:body>
            </w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);

        let body = pkg
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == rocx_store::NodeKind::Body)
            .expect("body");
        let (blocks, _) = super::walk_story_blocks_with_package_for_mode(
            &pkg,
            pkg.main_part_id(),
            body,
            MarkupViewMode::NoMarkup,
            &MarkupFilter::default(),
        );
        assert_eq!(blocks.len(), 1);
        let StoryBlock::Paragraph(sp) = &blocks[0] else {
            panic!("expected paragraph");
        };

        let theme = crate::theme::ThemeCatalog::default();
        let compat = crate::compat::CompatibilityProfile::default();
        let cascade = crate::cascade::StyleCascade::from_package(&pkg, &theme, &compat);
        let para_style = cascade.resolve_paragraph(None, None, None);
        let walked = super::walk_paragraph_inlines(
            &pkg,
            pkg.main_part_id(),
            &cascade,
            &para_style,
            &sp.element,
        );
        let texts: String = walked
            .tokens
            .iter()
            .filter_map(|tok| match tok {
                InlineToken::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, "WildQualNestedOk");
    }

    #[test]
    fn walker_propagates_ancestor_mce_scope_into_table_cells_and_wrappers() {
        let mc_ns = rocx_store::MC_NS;
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{mc_ns}"
              xmlns:rootext="urn:example:root-ext" xmlns:rootdrop="urn:example:root-drop"
              mc:Ignorable="rootext rootdrop" mc:ProcessContent="rootext:*">
              <w:body xmlns:bodyext="urn:example:body-ext" mc:Ignorable="bodyext" mc:ProcessContent="bodyext:*">
                <w:sdt xmlns:sdtext="urn:example:sdt-ext" mc:Ignorable="sdtext" mc:ProcessContent="sdtext:*">
                  <w:sdtContent>
                    <w:ins w:id="1" w:author="Tester" xmlns:insext="urn:example:ins-ext" mc:Ignorable="insext" mc:ProcessContent="insext:*">
                      <bodyext:outer xmlns:wrapext="urn:example:wrap-ext" mc:Ignorable="wrapext" mc:ProcessContent="wrapext:*">
                        <w:p>
                          <sdtext:a><insext:b><wrapext:c><w:r><w:t>BodyWrapper</w:t></w:r></wrapext:c></insext:b></sdtext:a>
                        </w:p>
                        <w:tbl>
                          <w:tr>
                            <w:tc>
                              <rootext:cellKeep><sdtext:cellSdt><w:p><w:r><w:t>CellInherited</w:t></w:r></w:p></sdtext:cellSdt></rootext:cellKeep>
                              <rootdrop:cellDrop><w:p><w:r><w:t>CellDropped</w:t></w:r></w:p></rootdrop:cellDrop>
                            </w:tc>
                          </w:tr>
                        </w:tbl>
                      </bodyext:outer>
                    </w:ins>
                  </w:sdtContent>
                </w:sdt>
              </w:body>
            </w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);

        let body = pkg
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == rocx_store::NodeKind::Body)
            .expect("body");
        let (blocks, _) = super::walk_story_blocks_with_package_for_mode(
            &pkg,
            pkg.main_part_id(),
            body,
            MarkupViewMode::NoMarkup,
            &MarkupFilter::default(),
        );
        assert_eq!(blocks.len(), 2);

        let StoryBlock::Paragraph(sp) = &blocks[0] else {
            panic!("expected paragraph");
        };
        assert!(sp.mce_scope.is_rooted());
        assert!(sp.mce_scope.resolve_prefix(Some("sdtext")).is_some());
        assert!(sp.mce_scope.resolve_prefix(Some("insext")).is_some());
        assert!(sp.mce_scope.resolve_prefix(Some("wrapext")).is_some());

        let theme = crate::theme::ThemeCatalog::default();
        let compat = crate::compat::CompatibilityProfile::default();
        let cascade = crate::cascade::StyleCascade::from_package(&pkg, &theme, &compat);
        let para_style = cascade.resolve_paragraph(None, None, None);
        let mut no_comments = Vec::new();
        let walked = super::walk_paragraph_inlines_for_story(
            &pkg,
            &cascade,
            &para_style,
            sp,
            MarkupWalkOptions::no_markup(&MarkupFilter::default()),
            &mut no_comments,
        );
        let p_text: String = walked
            .tokens
            .iter()
            .filter_map(|tok| match tok {
                InlineToken::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(p_text, "BodyWrapper");

        let StoryBlock::Table(tbl) = &blocks[1] else {
            panic!("expected table");
        };
        let tr = tbl.element.children[0].as_element().unwrap();
        let tc = tr.children[0].as_element().unwrap();
        let cell_scope = tbl.mce_scope.push_element(tr).push_element(tc).into_owned();
        let cell_blocks = super::walk_table_cell_blocks_with_scope_for_mode(
            &tbl.part_id,
            tc,
            MarkupViewMode::NoMarkup,
            &MarkupFilter::default(),
            &cell_scope,
        );
        assert_eq!(cell_blocks.len(), 1);
        let StoryBlock::Paragraph(cell_sp) = &cell_blocks[0] else {
            panic!("expected cell paragraph");
        };
        assert_eq!(
            cell_sp
                .element
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.is_wml("r"))
                .count(),
            1
        );

        // Also verify full layout pagination renders CellInherited (13 UTF-16 units) and omits CellDropped.
        let measurer = crate::tests::bundled_measurer();
        let layout = crate::layout_document_full(
            &pkg,
            &measurer,
            None,
            &crate::LayoutOptions::default(),
        )
        .expect("layout");
        let cell_paras: Vec<&crate::ParagraphBox> = layout
            .pages
            .iter()
            .flat_map(|p| p.columns.iter())
            .flat_map(|c| c.blocks.iter())
            .filter_map(|b| match b {
                crate::BlockBox::Table(t) => Some(t),
                _ => None,
            })
            .flat_map(|t| t.rows.iter())
            .flat_map(|r| r.cells.iter())
            .flat_map(|c| c.blocks.iter())
            .filter_map(|b| match b {
                crate::BlockBox::Paragraph(p) => Some(p.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(cell_paras.len(), 1);
        assert_eq!(
            cell_paras[0].utf16_len,
            "CellInherited".encode_utf16().count() as u32
        );
    }

    #[test]
    fn walks_all_eight_gallery_and_repeating_section_sdt_kinds() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:w15="{W15_NS}">
                <w:body>
                    <w:sdt><w:sdtPr><w:group/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>G</w:t></w:r></w:p></w:sdtContent></w:sdt>
                    <w:sdt><w:sdtPr><w:equation/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>E</w:t></w:r></w:p></w:sdtContent></w:sdt>
                    <w:sdt><w:sdtPr><w:citation/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>C</w:t></w:r></w:p></w:sdtContent></w:sdt>
                    <w:sdt><w:sdtPr><w:bibliography/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>B</w:t></w:r></w:p></w:sdtContent></w:sdt>
                    <w:sdt><w:sdtPr><w:docPartObj/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>DO</w:t></w:r></w:p></w:sdtContent></w:sdt>
                    <w:sdt><w:sdtPr><w:docPartList/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>DL</w:t></w:r></w:p></w:sdtContent></w:sdt>
                    <w:sdt><w:sdtPr><w15:repeatingSection/></w:sdtPr><w:sdtContent>
                        <w:sdt><w:sdtPr><w15:repeatingSectionItem/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Item</w:t></w:r></w:p></w:sdtContent></w:sdt>
                    </w:sdtContent></w:sdt>
                </w:body>
            </w:document>"#,
            W15_NS = rocx_store::W15_NS
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let body = pkg
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == rocx_store::NodeKind::Body)
            .unwrap();
        let (blocks, _) = super::walk_story_blocks(pkg.main_part_id(), body);
        assert_eq!(blocks.len(), 7);
        let expected_kinds = [
            "group",
            "equation",
            "citation",
            "bibliography",
            "docPartObj",
            "docPartList",
            "repeatingSection",
        ];
        for (idx, exp) in expected_kinds.iter().enumerate() {
            let StoryBlock::Paragraph(sp) = &blocks[idx] else {
                panic!("expected wrapped paragraph at {idx}");
            };
            let box_kind = sp.enclosing_sdts[0].to_control_box("x", false);
            assert_eq!(box_kind.control_kind.as_ref(), *exp);
            if idx == 6 {
                assert_eq!(
                    sp.enclosing_sdts[1]
                        .to_control_box("x", false)
                        .control_kind
                        .as_ref(),
                    "repeatingSectionItem"
                );
            }
        }
    }
}
