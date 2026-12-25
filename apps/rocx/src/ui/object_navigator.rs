//! Full Object Navigator model (`doc.listObjects` + `nav.goTo`), per-heading word/char
//! counts (LibreOffice v25.8 style), and collapsible `Objects` sub-tab UI.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use rocx_commands::{
    CommandError, CommandRequest, DocumentSelection, EditorSession, count_words_in_text,
};
use rocx_contracts::{CommandId, NodeId, PartId};
use rocx_i18n::Catalog;
use rocx_layout::fields::parse_field_instruction;
use rocx_layout::{BlockBox, CaretPosition, DocumentLayout, FieldKind, InlineSpacerKind};
use rocx_store::ops::find_element_in_part;
use rocx_store::{
    ContentControlKind, ContentControlSummary, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    OoxmlPart, XmlNamespace, format_inline_citation, list_document_content_controls,
    list_master_subdocs, omml_to_latex, project_final_paragraph_text,
    read_bibliography_from_package, read_embedded_object_summary, read_shape_summary,
    read_smartart_spec,
};
use serde_json::{Value, json};

use crate::feature_groups::FeatureVisibility;
use crate::ui::canvas_interaction::part_id_to_story_scope;
use crate::ui::ribbon::nav_scroll_content_padding_right_px;
use crate::ui::slot_widgets::lucide_15_icon;

const MAX_BLOCK_DEPTH: usize = 32;
const MAX_LABEL_CHARS: usize = 64;

/// Callback taking a navigator object item for one-click jump (`nav.goTo`).
pub type NavigatorObjectJumpCallback = Rc<dyn Fn(NavigatorObjectItem, &mut Window, &mut App)>;

/// Callback toggling collapse/expand state for one navigator category.
pub type NavigatorCategoryToggleCallback = Rc<dyn Fn(NavigatorObjectKind, &mut Window, &mut App)>;

/// Categorized document object kinds displayed in the Navigation Pane's `Objects` tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NavigatorObjectKind {
    Tables,
    Images,
    ShapesAndTextBoxes,
    SmartArt,
    Equations,
    MediaOle,
    FormControls,
    Captions,
    Bookmarks,
    Sections,
    Hyperlinks,
    Footnotes,
    Endnotes,
    Comments,
    Fields,
    IndexEntries,
    Citations,
    Subdocuments,
}

impl NavigatorObjectKind {
    /// Canonical display order of all 18 object categories.
    pub const ALL: [Self; 18] = [
        Self::Tables,
        Self::Images,
        Self::ShapesAndTextBoxes,
        Self::SmartArt,
        Self::Equations,
        Self::MediaOle,
        Self::FormControls,
        Self::Captions,
        Self::Bookmarks,
        Self::Sections,
        Self::Hyperlinks,
        Self::Footnotes,
        Self::Endnotes,
        Self::Comments,
        Self::Fields,
        Self::IndexEntries,
        Self::Citations,
        Self::Subdocuments,
    ];

    /// Localization key for the category heading label.
    #[must_use]
    pub const fn i18n_key(self) -> &'static str {
        match self {
            Self::Tables => "navigator.tables",
            Self::Images => "navigator.images",
            Self::ShapesAndTextBoxes => "navigator.shapes",
            Self::SmartArt => "navigator.smartArt",
            Self::Equations => "navigator.equations",
            Self::MediaOle => "navigator.mediaOle",
            Self::FormControls => "navigator.formControls",
            Self::Captions => "navigator.captions",
            Self::Bookmarks => "navigator.bookmarks",
            Self::Sections => "navigator.sections",
            Self::Hyperlinks => "navigator.hyperlinks",
            Self::Footnotes => "navigator.footnotes",
            Self::Endnotes => "navigator.endnotes",
            Self::Comments => "navigator.comments",
            Self::Fields => "navigator.fields",
            Self::IndexEntries => "navigator.indexEntries",
            Self::Citations => "navigator.citations",
            Self::Subdocuments => "navigator.subdocuments",
        }
    }

    /// `nav.goTo` target `kind` identifier for this category.
    #[must_use]
    pub const fn goto_kind(self) -> &'static str {
        match self {
            Self::Tables => "table",
            Self::Images => "image",
            Self::ShapesAndTextBoxes => "shape",
            Self::SmartArt => "smartArt",
            Self::Equations => "equation",
            Self::MediaOle => "mediaOle",
            Self::FormControls => "formControl",
            Self::Captions => "caption",
            Self::Bookmarks => "bookmark",
            Self::Sections => "section",
            Self::Hyperlinks => "hyperlink",
            Self::Footnotes => "footnote",
            Self::Endnotes => "endnote",
            Self::Comments => "comment",
            Self::Fields => "field",
            Self::IndexEntries => "indexEntry",
            Self::Citations => "citation",
            Self::Subdocuments => "subdocument",
        }
    }

    /// JSON array/count key returned by `doc.listObjects` or navigator category id.
    #[must_use]
    pub const fn json_key(self) -> &'static str {
        match self {
            Self::Tables => "tables",
            Self::Images => "images",
            Self::ShapesAndTextBoxes => "shapes",
            Self::SmartArt => "smartArt",
            Self::Equations => "equations",
            Self::MediaOle => "mediaOle",
            Self::FormControls => "formControls",
            Self::Captions => "captions",
            Self::Bookmarks => "bookmarks",
            Self::Sections => "sections",
            Self::Hyperlinks => "hyperlinks",
            Self::Footnotes => "footnotes",
            Self::Endnotes => "endnotes",
            Self::Comments => "comments",
            Self::Fields => "fields",
            Self::IndexEntries => "indexEntries",
            Self::Citations => "citations",
            Self::Subdocuments => "subdocuments",
        }
    }

    /// Bundled Lucide icon (`1.5px` stroke width) for this object category.
    #[must_use]
    pub const fn icon(self) -> IconName {
        match self {
            Self::Tables => IconName::Table,
            Self::Images => IconName::Image,
            Self::ShapesAndTextBoxes => IconName::Frame,
            Self::SmartArt => IconName::ListTree,
            Self::Equations => IconName::Sigma,
            Self::MediaOle => IconName::Paperclip,
            Self::FormControls => IconName::CircleCheck,
            Self::Captions => IconName::BookOpenText,
            Self::Bookmarks => IconName::Bookmark,
            Self::Sections => IconName::FileText,
            Self::Hyperlinks => IconName::Link,
            Self::Footnotes => IconName::List,
            Self::Endnotes => IconName::ListOrdered,
            Self::Comments => IconName::MessagesSquare,
            Self::Fields => IconName::SlidersHorizontal,
            Self::IndexEntries => IconName::ListTree,
            Self::Citations => IconName::BookOpen,
            Self::Subdocuments => IconName::FolderOpen,
        }
    }
}

/// Single object entry projected from `doc.listObjects` for the Object Navigator tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavigatorObjectItem {
    pub kind: NavigatorObjectKind,
    pub index: usize,
    pub label: String,
    pub detail: String,
    pub target_paragraph_id: Option<NodeId>,
    pub target_node_id: Option<NodeId>,
    pub target_part_id: Option<PartId>,
    pub bookmark_name: Option<String>,
    pub page_index: Option<usize>,
}

/// Per-heading word & character counts (LibreOffice v25.8 outline subtree span).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadingCountStats {
    pub target_paragraph_id: NodeId,
    pub title: String,
    pub level: u8,
    pub word_count: usize,
    pub char_count: usize,
}

/// One category bucket inside [`ObjectNavigatorModel`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavigatorCategoryGroup {
    pub kind: NavigatorObjectKind,
    pub items: Vec<NavigatorObjectItem>,
    pub total_count: usize,
}

/// Complete categorized Object Navigator + per-heading stats model.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ObjectNavigatorModel {
    pub categories: Vec<NavigatorCategoryGroup>,
    pub counts: BTreeMap<NavigatorObjectKind, usize>,
    pub heading_stats: Vec<HeadingCountStats>,
    pub truncated: bool,
}

impl ObjectNavigatorModel {
    /// Returns the total object count reported for `kind`.
    #[must_use]
    pub fn count(&self, kind: NavigatorObjectKind) -> usize {
        self.counts.get(&kind).copied().unwrap_or(0)
    }

    /// Returns the parsed items slice for `kind`.
    #[must_use]
    pub fn items(&self, kind: NavigatorObjectKind) -> &[NavigatorObjectItem] {
        self.categories
            .iter()
            .find(|g| g.kind == kind)
            .map_or(&[], |g| g.items.as_slice())
    }

    /// Looks up precomputed LibreOffice-style word/char counts for `para_id`.
    #[must_use]
    pub fn heading_stats_for(&self, para_id: NodeId) -> Option<&HeadingCountStats> {
        self.heading_stats
            .iter()
            .find(|h| h.target_paragraph_id == para_id)
    }

    /// Returns the sum of all category counts.
    #[must_use]
    pub fn total_objects(&self) -> usize {
        self.counts.values().copied().sum()
    }
}

mod object_navigator_operations;
#[cfg(test)]
pub(crate) use self::object_navigator_operations::scan_body_field_instructions;

pub use self::object_navigator_operations::{
    collect_object_navigator, compute_heading_word_char_stats, jump_to_navigator_object,
};

mod nav_objects_body;
#[cfg(test)]
use self::nav_objects_body::format_item_text;
pub use self::nav_objects_body::render_nav_objects_body;
use self::nav_objects_body::{
    collect_caption_items, collect_citation_items, collect_index_entry_items,
    collect_subdocument_items, first_paragraph_in_block, page_badge, parse_category_items,
    truncate_label,
};

#[derive(Default)]
struct M18NavigatorBuckets {
    shapes: Vec<NavigatorObjectItem>,
    smart_art: Vec<NavigatorObjectItem>,
    equations: Vec<NavigatorObjectItem>,
    media_ole: Vec<NavigatorObjectItem>,
    form_controls: Vec<NavigatorObjectItem>,
}

#[derive(Default)]
struct LayoutPageMaps {
    para_pages: BTreeMap<NodeId, usize>,
    subdoc_pages: BTreeMap<NodeId, usize>,
    drawing_pages: BTreeMap<NodeId, usize>,
}

impl LayoutPageMaps {
    fn resolve_page(&self, node_id: Option<NodeId>, para_id: Option<NodeId>) -> Option<usize> {
        node_id
            .and_then(|nid| self.drawing_pages.get(&nid).copied())
            .or_else(|| para_id.and_then(|pid| self.para_pages.get(&pid).copied()))
    }
}

#[cfg(test)]
mod tests;
