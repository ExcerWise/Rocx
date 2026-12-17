//! Story container walker, SDT/form-field metadata extraction, and final-markup
//! paragraph inline projection aligned with `rocx_store::project_final_paragraph_text`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{
    AuthorColorIndex, FormValidationRule, HalfPoints, MarkupFilter, MarkupViewMode, NodeId, PartId,
    RevisionDecoration, RevisionKind, RubyAlign, sanitize_hyperlink_url,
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

mod walk;

mod token;

mod legacy_ff_data;
pub(crate) use self::legacy_ff_data::{block_revision_kind, elem_author_opt, rev_author_visible};
use self::legacy_ff_data::{
    build_story_paragraph, collect_block_sdt_plain_text, collect_plain_text_shallow,
    compute_markup_catalog_digest, compute_sdt_validation_error, elem_wml_id_opt, find_sdt_content,
    is_transparent_block_wrapper, parse_legacy_ff_data, scan_part_for_markup,
    sdt_content_has_drawing, simple_sdt_control_kind,
};
pub use self::legacy_ff_data::{
    parse_sdt_metadata, walk_story_blocks, walk_story_blocks_for_mode,
    walk_story_blocks_with_package_for_mode, walk_story_blocks_with_scope_for_mode,
    walk_table_cell_blocks, walk_table_cell_blocks_for_mode,
    walk_table_cell_blocks_with_scope_for_mode,
};

mod walk_paragraph_inlines;
use self::walk_paragraph_inlines::{
    decode_symbol_elem, find_wml_child, find_wml_val, first_token_style,
    is_skipped_non_revision_inline, is_skipped_non_revision_run_child, on_off_is_true,
    parse_ruby_pr_elem, pict_has_absolute_shape, resolve_hyperlink_target,
};
pub(crate) use self::walk_paragraph_inlines::{
    is_bidi_control_char, scan_paragraph_bookmarks_and_refs_for_mode,
};
pub use self::walk_paragraph_inlines::{
    walk_paragraph_inlines, walk_paragraph_inlines_for_mode, walk_paragraph_inlines_for_story,
};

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
        let logical = self
            .mce
            .logical_children(children, scope, depth, MAX_WALK_DEPTH);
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
                self.walk_paragraph_element(elem, block_rev, allow_del_text, child_scope.as_ref());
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
                    self.walk_children(&elem.children, depth + 1, next_rev.as_ref(), false, scope);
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
            m.block_has_picture = sdt_content_has_drawing(c, &self.mce, content_scope.as_ref(), 0);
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
            let logical = self
                .mce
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

struct InlineWalkSource<'a> {
    part_id: &'a PartId,
    paragraph: &'a OoxmlElement,
    para_scope: &'a MceScope,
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

#[cfg(test)]
mod tests;
