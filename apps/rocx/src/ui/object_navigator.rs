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
use rocx_commands::{CommandError, CommandRequest, DocumentSelection, EditorSession};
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

/// Collects categorized document objects via `doc.listObjects` and computes per-heading
/// word/character counts against `layout` (when available).
#[must_use]
pub fn collect_object_navigator(
    session: &mut EditorSession,
    layout: Option<&DocumentLayout>,
) -> ObjectNavigatorModel {
    let payload = CommandId::new("doc.listObjects")
        .ok()
        .and_then(|id| {
            session
                .execute_command(CommandRequest::new(id, json!({})))
                .ok()
        })
        .map(|out| out.data)
        .unwrap_or(Value::Null);

    let maps = layout.map(index_layout_pages).unwrap_or_default();
    let page_map = &maps.para_pages;
    let subdoc_pages = &maps.subdoc_pages;
    let field_instrs = scan_body_field_instructions(session.package().main_part());
    let m18_scan = collect_m18_navigator_buckets(session.package(), &maps);
    let mut counts = BTreeMap::new();
    let mut categories = Vec::with_capacity(NavigatorObjectKind::ALL.len());
    for kind in NavigatorObjectKind::ALL {
        let items = match kind {
            NavigatorObjectKind::ShapesAndTextBoxes => m18_scan.shapes.clone(),
            NavigatorObjectKind::SmartArt => m18_scan.smart_art.clone(),
            NavigatorObjectKind::Equations => m18_scan.equations.clone(),
            NavigatorObjectKind::MediaOle => m18_scan.media_ole.clone(),
            NavigatorObjectKind::FormControls => m18_scan.form_controls.clone(),
            NavigatorObjectKind::Captions => {
                collect_caption_items(session, layout, &field_instrs, page_map)
            }
            NavigatorObjectKind::IndexEntries => {
                collect_index_entry_items(layout, &field_instrs, page_map)
            }
            NavigatorObjectKind::Citations => {
                collect_citation_items(session, &field_instrs, page_map)
            }
            NavigatorObjectKind::Subdocuments => {
                collect_subdocument_items(session, subdoc_pages, page_map)
            }
            _ => parse_category_items(&payload, kind, &maps),
        };
        let total_count = match kind {
            NavigatorObjectKind::ShapesAndTextBoxes
            | NavigatorObjectKind::SmartArt
            | NavigatorObjectKind::Equations
            | NavigatorObjectKind::MediaOle
            | NavigatorObjectKind::FormControls
            | NavigatorObjectKind::Captions
            | NavigatorObjectKind::IndexEntries
            | NavigatorObjectKind::Citations
            | NavigatorObjectKind::Subdocuments => items.len(),
            _ => payload
                .get("counts")
                .and_then(|c| c.get(kind.json_key()))
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(items.len()),
        };
        counts.insert(kind, total_count);
        categories.push(NavigatorCategoryGroup {
            kind,
            items,
            total_count,
        });
    }

    let truncated = payload
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let heading_stats = layout
        .map(|l| compute_heading_word_char_stats(session, l))
        .unwrap_or_default();

    ObjectNavigatorModel {
        categories,
        counts,
        heading_stats,
        truncated,
    }
}

/// Jumps the editor caret to `item` via `nav.goTo`, returning resolved target `pageIndex` if available.
pub fn jump_to_navigator_object(
    session: &mut EditorSession,
    item: &NavigatorObjectItem,
) -> Result<Option<usize>, CommandError> {
    if matches!(
        item.kind,
        NavigatorObjectKind::ShapesAndTextBoxes
            | NavigatorObjectKind::SmartArt
            | NavigatorObjectKind::Equations
            | NavigatorObjectKind::MediaOle
            | NavigatorObjectKind::FormControls
    ) {
        return jump_to_m18_navigator_item(session, item);
    }
    if matches!(
        item.kind,
        NavigatorObjectKind::Captions
            | NavigatorObjectKind::IndexEntries
            | NavigatorObjectKind::Citations
            | NavigatorObjectKind::Subdocuments
    ) {
        let pid = item.target_paragraph_id.ok_or_else(|| {
            CommandError::BadRequest(format!(
                "{} item has no target paragraph",
                item.kind.goto_kind()
            ))
        })?;
        let cmd_id = CommandId::new("nav.goTo")?;
        let outcome = session.execute_command(CommandRequest::new(
            cmd_id,
            json!({ "kind": item.kind.goto_kind(), "paragraphId": pid.0 }),
        ))?;
        let page_index = item.page_index.or_else(|| {
            outcome
                .data
                .get("pageIndex")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
        });
        return Ok(page_index);
    }
    let params = match (item.kind, item.bookmark_name.as_deref()) {
        (NavigatorObjectKind::Bookmarks, Some(name)) if !name.is_empty() => {
            json!({ "kind": "bookmark", "name": name })
        }
        _ => json!({ "kind": item.kind.goto_kind(), "value": item.index + 1 }),
    };
    let cmd_id = CommandId::new("nav.goTo")?;
    let outcome = session.execute_command(CommandRequest::new(cmd_id, params))?;
    if item.kind == NavigatorObjectKind::Images
        && let Some(nid) = item.target_node_id
    {
        let mut sel = session.selection().clone();
        sel.set_selected_drawing(Some(nid));
        let _ = session.set_selection(sel);
    }
    let page_index = item.page_index.or_else(|| {
        outcome
            .data
            .get("pageIndex")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
    });
    Ok(page_index)
}

fn jump_to_m18_navigator_item(
    session: &mut EditorSession,
    item: &NavigatorObjectItem,
) -> Result<Option<usize>, CommandError> {
    let part_id = item
        .target_part_id
        .clone()
        .unwrap_or_else(|| session.package().main_part_id().clone());
    if let Some(target_node) = item.target_node_id {
        let exists = session
            .package()
            .part(&part_id)
            .is_some_and(|p| find_element_in_part(p, target_node).is_some());
        if !exists {
            return Err(CommandError::BadRequest(format!(
                "{} target `{target_node:?}` no longer exists",
                item.kind.goto_kind()
            )));
        }
    }
    let pid = item.target_paragraph_id.ok_or_else(|| {
        CommandError::BadRequest(format!(
            "{} item has no target paragraph",
            item.kind.goto_kind()
        ))
    })?;
    let mut page_index = item.page_index;
    if part_id == *session.package().main_part_id() {
        let cmd_id = CommandId::new("nav.goTo")?;
        let outcome = session.execute_command(CommandRequest::new(
            cmd_id,
            json!({ "kind": item.kind.goto_kind(), "paragraphId": pid.0 }),
        ))?;
        page_index = page_index.or_else(|| {
            outcome
                .data
                .get("pageIndex")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
        });
    } else if let Some(scope) = part_id_to_story_scope(session.package(), &part_id) {
        let caret = CaretPosition {
            part_id,
            paragraph_id: pid,
            utf16_offset: 0,
        };
        session.set_selection(DocumentSelection::collapsed(scope, caret))?;
    }
    match item.kind {
        NavigatorObjectKind::ShapesAndTextBoxes
        | NavigatorObjectKind::SmartArt
        | NavigatorObjectKind::MediaOle => {
            let mut sel = session.selection().clone();
            sel.set_selected_drawing(item.target_node_id);
            let _ = session.set_selection(sel);
        }
        NavigatorObjectKind::FormControls => {
            let mut sel = session.selection().clone();
            sel.set_selected_sdt(item.target_node_id);
            let _ = session.set_selection(sel);
        }
        _ => {}
    }
    Ok(page_index)
}

#[derive(Default)]
struct M18NavigatorBuckets {
    shapes: Vec<NavigatorObjectItem>,
    smart_art: Vec<NavigatorObjectItem>,
    equations: Vec<NavigatorObjectItem>,
    media_ole: Vec<NavigatorObjectItem>,
    form_controls: Vec<NavigatorObjectItem>,
}

fn story_part_ids_ordered(pkg: &OoxmlPackage) -> Vec<PartId> {
    let main_id = pkg.main_part_id().clone();
    let mut out = vec![main_id.clone()];
    for part_id in pkg.parts().keys() {
        if *part_id != main_id
            && !part_id.as_str().ends_with(".rels")
            && part_id_to_story_scope(pkg, part_id).is_some()
        {
            out.push(part_id.clone());
        }
    }
    out
}

fn collect_m18_navigator_buckets(pkg: &OoxmlPackage, maps: &LayoutPageMaps) -> M18NavigatorBuckets {
    let mut buckets = M18NavigatorBuckets::default();
    for part_id in story_part_ids_ordered(pkg) {
        let Some(part) = pkg.part(&part_id) else {
            continue;
        };
        scan_m18_part_element(pkg, &part_id, &part.root, None, maps, &mut buckets);
    }
    for ctl in list_document_content_controls(pkg) {
        buckets.form_controls.push(build_form_control_nav_item(
            pkg,
            &ctl,
            buckets.form_controls.len(),
            &maps.para_pages,
        ));
    }
    buckets
}

fn scan_m18_part_element(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
    cur_para: Option<NodeId>,
    maps: &LayoutPageMaps,
    buckets: &mut M18NavigatorBuckets,
) {
    let next_para = if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        Some(elem.id)
    } else {
        cur_para
    };
    if elem.namespace == XmlNamespace::Omml
        && matches!(elem.local_name.as_ref(), "oMathPara" | "oMath")
    {
        let page_index = maps.resolve_page(Some(elem.id), next_para);
        let latex = omml_to_latex(elem);
        let label = if latex.trim().is_empty() {
            format!("Equation #{}", buckets.equations.len() + 1)
        } else {
            truncate_label(&latex)
        };
        buckets.equations.push(NavigatorObjectItem {
            kind: NavigatorObjectKind::Equations,
            index: buckets.equations.len(),
            label,
            detail: page_badge(page_index),
            target_paragraph_id: next_para,
            target_node_id: Some(elem.id),
            target_part_id: Some(part_id.clone()),
            bookmark_name: None,
            page_index,
        });
        return;
    }
    if elem.kind == NodeKind::Drawing || elem.kind == NodeKind::EmbeddedObject {
        record_m18_drawing_or_media(pkg, part_id, elem, next_para, maps, buckets);
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            scan_m18_part_element(pkg, part_id, ce, next_para, maps, buckets);
        }
    }
}

fn record_m18_drawing_or_media(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
    cur_para: Option<NodeId>,
    maps: &LayoutPageMaps,
    buckets: &mut M18NavigatorBuckets,
) {
    let page_index = maps.resolve_page(Some(elem.id), cur_para);
    if let Some(summary) = read_embedded_object_summary(pkg, part_id, elem, cur_para) {
        let lbl = if summary.label.trim().is_empty() {
            format!("{} #{}", summary.kind_badge, buckets.media_ole.len() + 1)
        } else {
            truncate_label(&summary.label)
        };
        let pg = page_badge(page_index);
        let detail = if pg.is_empty() {
            summary.kind_badge
        } else {
            format!("{} · {pg}", summary.kind_badge)
        };
        buckets.media_ole.push(NavigatorObjectItem {
            kind: NavigatorObjectKind::MediaOle,
            index: buckets.media_ole.len(),
            label: lbl,
            detail,
            target_paragraph_id: cur_para,
            target_node_id: Some(elem.id),
            target_part_id: Some(part_id.clone()),
            bookmark_name: None,
            page_index,
        });
        return;
    }
    if elem.kind != NodeKind::Drawing {
        return;
    }
    if let Some(spec) = read_smartart_spec(pkg, part_id, elem.id) {
        let first_lbl = spec
            .nodes
            .first()
            .map(|n| n.label.trim())
            .filter(|s| !s.is_empty());
        let raw = first_lbl.unwrap_or(spec.layout.as_id_str());
        buckets.smart_art.push(NavigatorObjectItem {
            kind: NavigatorObjectKind::SmartArt,
            index: buckets.smart_art.len(),
            label: truncate_label(raw),
            detail: page_badge(page_index),
            target_paragraph_id: cur_para,
            target_node_id: Some(elem.id),
            target_part_id: Some(part_id.clone()),
            bookmark_name: None,
            page_index,
        });
        return;
    }
    if let Some(shape) = read_shape_summary(pkg, part_id, elem.id) {
        let text = shape.body_text.trim();
        let raw = if !text.is_empty() {
            text
        } else if !shape.name.trim().is_empty() {
            shape.name.trim()
        } else if let Some(ref p) = shape.raw_preset {
            p.as_str()
        } else {
            "Shape"
        };
        buckets.shapes.push(NavigatorObjectItem {
            kind: NavigatorObjectKind::ShapesAndTextBoxes,
            index: buckets.shapes.len(),
            label: truncate_label(raw),
            detail: page_badge(page_index),
            target_paragraph_id: cur_para,
            target_node_id: Some(elem.id),
            target_part_id: Some(part_id.clone()),
            bookmark_name: None,
            page_index,
        });
    }
}

fn build_form_control_nav_item(
    pkg: &OoxmlPackage,
    ctl: &ContentControlSummary,
    index: usize,
    page_map: &BTreeMap<NodeId, usize>,
) -> NavigatorObjectItem {
    let target_pid = pkg
        .part(&ctl.part_id)
        .and_then(|p| find_control_paragraph(p, ctl.sdt_id));
    let page_index = target_pid.and_then(|pid| page_map.get(&pid).copied());
    let kind_name = match &ctl.kind {
        ContentControlKind::PlainText => "Plain Text",
        ContentControlKind::RichText => "Rich Text",
        ContentControlKind::Checkbox { .. } => "Checkbox",
        ContentControlKind::Dropdown {
            combo_box: true, ..
        } => "Combo Box",
        ContentControlKind::Dropdown {
            combo_box: false, ..
        } => "Drop-Down",
        ContentControlKind::Date { .. } => "Date",
        ContentControlKind::Picture => "Picture",
        ContentControlKind::SignatureLine => "Signature Line",
        ContentControlKind::Group => "Group",
        ContentControlKind::Equation => "Equation",
        ContentControlKind::Citation => "Citation",
        ContentControlKind::Bibliography => "Bibliography",
        ContentControlKind::DocPartObj { .. } => "Building Block",
        ContentControlKind::DocPartList { .. } => "Building Block Gallery",
        ContentControlKind::RepeatingSection { .. } => "Repeating Section",
        ContentControlKind::RepeatingSectionItem => "Repeating Section Item",
    };
    let label = ctl
        .alias
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| ctl.tag.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        .map_or_else(|| format!("{kind_name} #{}", index + 1), truncate_label);
    let state_txt = match &ctl.kind {
        ContentControlKind::Checkbox { checked } => {
            if *checked {
                "[x]"
            } else {
                "[ ]"
            }
        }
        _ => ctl.current_value.trim(),
    };
    let pg = page_badge(page_index);
    let detail = match (state_txt.is_empty(), pg.is_empty()) {
        (false, false) => format!("{state_txt} · {pg}"),
        (false, true) => truncate_label(state_txt),
        (true, false) => pg,
        (true, true) => kind_name.to_owned(),
    };
    NavigatorObjectItem {
        kind: NavigatorObjectKind::FormControls,
        index,
        label,
        detail,
        target_paragraph_id: target_pid,
        target_node_id: Some(ctl.sdt_id),
        target_part_id: Some(ctl.part_id.clone()),
        bookmark_name: None,
        page_index,
    }
}

fn find_control_paragraph(part: &OoxmlPart, target_id: NodeId) -> Option<NodeId> {
    fn walk_enclosing(
        elem: &OoxmlElement,
        target: NodeId,
        cur_p: Option<NodeId>,
    ) -> Option<NodeId> {
        let next_p = if elem.kind == NodeKind::Paragraph {
            Some(elem.id)
        } else {
            cur_p
        };
        if elem.id == target {
            return next_p;
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find_map(|c| walk_enclosing(c, target, next_p))
    }
    find_element_in_part(part, target_id)
        .and_then(first_paragraph_in_block)
        .or_else(|| walk_enclosing(&part.root, target_id, None))
}

/// Computes LibreOffice v25.8 style per-heading word & character counts across the section
/// owned by each heading (`start` up to the next heading of equal or higher level).
#[must_use]
pub fn compute_heading_word_char_stats(
    session: &EditorSession,
    layout: &DocumentLayout,
) -> Vec<HeadingCountStats> {
    let body_paragraphs = session.store().body().index().paragraphs();
    let main_part = session.package().main_part();

    let mut para_ord = BTreeMap::new();
    let mut prefix_words = Vec::with_capacity(body_paragraphs.len() + 1);
    let mut prefix_chars = Vec::with_capacity(body_paragraphs.len() + 1);
    prefix_words.push(0_usize);
    prefix_chars.push(0_usize);

    for (ord, &pid) in body_paragraphs.iter().enumerate() {
        para_ord.insert(pid, ord);
        let (w, c) = find_element_in_part(main_part, pid).map_or((0, 0), |elem| {
            let text = project_final_paragraph_text(elem);
            (text.split_whitespace().count(), text.chars().count())
        });
        let prev_w = prefix_words.last().copied().unwrap_or(0);
        let prev_c = prefix_chars.last().copied().unwrap_or(0);
        prefix_words.push(prev_w.saturating_add(w));
        prefix_chars.push(prev_c.saturating_add(c));
    }

    let headings: Vec<_> = layout
        .toc_entries
        .iter()
        .filter(|entry| entry.tc_identifier.is_none() && (1..=9).contains(&entry.level))
        .collect();

    let mut stats = Vec::with_capacity(headings.len());
    for (idx, h) in headings.iter().enumerate() {
        let Some(&start_ord) = para_ord.get(&h.target_paragraph_id) else {
            stats.push(HeadingCountStats {
                target_paragraph_id: h.target_paragraph_id,
                title: h.title.clone(),
                level: h.level,
                word_count: 0,
                char_count: 0,
            });
            continue;
        };
        let end_ord = headings
            .iter()
            .skip(idx + 1)
            .find_map(|next| {
                let next_ord = para_ord.get(&next.target_paragraph_id).copied()?;
                (next.level <= h.level && next_ord > start_ord).then_some(next_ord)
            })
            .unwrap_or(body_paragraphs.len());

        let word_count = prefix_words[end_ord].saturating_sub(prefix_words[start_ord]);
        let char_count = prefix_chars[end_ord].saturating_sub(prefix_chars[start_ord]);
        stats.push(HeadingCountStats {
            target_paragraph_id: h.target_paragraph_id,
            title: h.title.clone(),
            level: h.level,
            word_count,
            char_count,
        });
    }
    stats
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

fn index_layout_pages(layout: &DocumentLayout) -> LayoutPageMaps {
    let mut maps = LayoutPageMaps::default();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            index_blocks_pages(&col.blocks, page.page_index, 0, &mut maps);
        }
        for anc in page.floating_anchors.iter() {
            maps.drawing_pages
                .entry(anc.node_id)
                .or_insert(page.page_index);
            if let Some(db) = anc.drawing.as_ref() {
                maps.drawing_pages
                    .entry(db.node_id)
                    .or_insert(page.page_index);
                index_blocks_pages(&db.textbox_blocks, page.page_index, 1, &mut maps);
            }
        }
        index_blocks_pages(&page.footnotes, page.page_index, 0, &mut maps);
        index_blocks_pages(&page.endnotes, page.page_index, 0, &mut maps);
    }
    maps
}

fn index_blocks_pages(
    blocks: &[BlockBox],
    page_index: usize,
    depth: usize,
    maps: &mut LayoutPageMaps,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                maps.para_pages
                    .entry(para.paragraph_id)
                    .or_insert(page_index);
                for line in para.lines.iter() {
                    for sp in line.spacers.iter() {
                        match &sp.kind {
                            InlineSpacerKind::InlineDrawing(opt_db) => {
                                maps.drawing_pages.entry(sp.node_id).or_insert(page_index);
                                if let Some(db) = opt_db {
                                    maps.drawing_pages.entry(db.node_id).or_insert(page_index);
                                    index_blocks_pages(
                                        &db.textbox_blocks,
                                        page_index,
                                        depth + 1,
                                        maps,
                                    );
                                }
                            }
                            InlineSpacerKind::AttachmentCard(card) => {
                                maps.drawing_pages.entry(sp.node_id).or_insert(page_index);
                                maps.drawing_pages.entry(card.node_id).or_insert(page_index);
                            }
                            InlineSpacerKind::Equation(_) => {
                                maps.drawing_pages.entry(sp.node_id).or_insert(page_index);
                            }
                            _ => {}
                        }
                    }
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        index_blocks_pages(&cell.blocks, page_index, depth + 1, maps);
                    }
                }
            }
            BlockBox::SubDocument(subdoc) => {
                maps.subdoc_pages
                    .entry(subdoc.node_id)
                    .or_insert(page_index);
            }
        }
    }
}

fn collect_inline_text(root: &OoxmlElement, max_chars: usize) -> String {
    let mut out = String::new();
    let mut stack = vec![OoxmlNode::Element(std::sync::Arc::new(root.clone()))];
    while let Some(node) = stack.pop() {
        match node {
            OoxmlNode::Text(t) => {
                for ch in t.value.chars() {
                    if out.chars().count() >= max_chars {
                        return out;
                    }
                    out.push(ch);
                }
            }
            OoxmlNode::Element(el) => {
                for child in el.children.iter().rev() {
                    stack.push(child.clone());
                }
            }
        }
    }
    out
}

pub(crate) fn scan_body_field_instructions(part: &OoxmlPart) -> Vec<(NodeId, String)> {
    let mut out = Vec::new();
    let mut frames: Vec<(NodeId, String, bool)> = Vec::new();
    let mut stack: Vec<(&OoxmlElement, Option<NodeId>)> = vec![(&part.root, None)];

    while let Some((elem, cur_para)) = stack.pop() {
        if elem.is_wml("del")
            || elem.is_wml("moveFrom")
            || elem.is_wml("delInstrText")
            || matches!(
                elem.kind,
                NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
            )
        {
            continue;
        }
        let next_para = if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            Some(elem.id)
        } else {
            cur_para
        };
        if let Some(pid) = cur_para {
            if elem.is_wml("fldSimple") {
                if let Some(instr) = elem.wml_attr("instr").map(str::trim)
                    && !instr.is_empty()
                {
                    out.push((pid, instr.to_owned()));
                }
            } else if elem.is_wml("fldChar") {
                match elem.wml_attr("fldCharType") {
                    Some("begin") => frames.push((pid, String::new(), true)),
                    Some("separate") => {
                        if let Some(top) = frames.last_mut() {
                            top.2 = false;
                        }
                    }
                    Some("end") => {
                        if let Some((f_pid, instr, _)) = frames.pop() {
                            let trimmed = instr.trim().to_owned();
                            if !trimmed.is_empty() {
                                out.push((f_pid, trimmed));
                            }
                        }
                    }
                    _ => {}
                }
            } else if elem.is_wml("instrText")
                && let Some((_, buf, true)) = frames.last_mut()
            {
                buf.push_str(&collect_inline_text(elem, 256));
            }
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push((ce, next_para));
            }
        }
    }
    out
}

fn collect_caption_items(
    session: &EditorSession,
    layout: Option<&DocumentLayout>,
    field_instrs: &[(NodeId, String)],
    page_map: &BTreeMap<NodeId, usize>,
) -> Vec<NavigatorObjectItem> {
    if let Some(l) = layout {
        return l
            .caption_entries
            .iter()
            .enumerate()
            .map(|(index, cap)| {
                let raw_label = if cap.text.trim().is_empty() {
                    format!("{} {}", cap.label, cap.seq_value)
                } else {
                    cap.text.clone()
                };
                NavigatorObjectItem {
                    kind: NavigatorObjectKind::Captions,
                    index,
                    label: truncate_label(&raw_label),
                    detail: page_badge(Some(cap.page_index)),
                    target_paragraph_id: Some(cap.paragraph_id),
                    target_node_id: None,
                    target_part_id: None,
                    bookmark_name: cap.bookmark.clone(),
                    page_index: Some(cap.page_index),
                }
            })
            .collect();
    }
    let main_part = session.package().main_part();
    let mut seq_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut items = Vec::new();
    for (pid, instr) in field_instrs {
        if let FieldKind::Seq { identifier, .. } = parse_field_instruction(instr) {
            let count = seq_counts.entry(identifier.clone()).or_insert(0);
            *count += 1;
            let text = find_element_in_part(main_part, *pid)
                .map(project_final_paragraph_text)
                .unwrap_or_default();
            let raw_label = if text.trim().is_empty() {
                format!("{identifier} {count}")
            } else {
                text
            };
            let page_index = page_map.get(pid).copied();
            items.push(NavigatorObjectItem {
                kind: NavigatorObjectKind::Captions,
                index: items.len(),
                label: truncate_label(&raw_label),
                detail: page_badge(page_index),
                target_paragraph_id: Some(*pid),
                target_node_id: None,
                target_part_id: None,
                bookmark_name: None,
                page_index,
            });
        }
    }
    items
}

fn collect_index_entry_items(
    layout: Option<&DocumentLayout>,
    field_instrs: &[(NodeId, String)],
    page_map: &BTreeMap<NodeId, usize>,
) -> Vec<NavigatorObjectItem> {
    if let Some(l) = layout {
        return l
            .index_entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let raw_label = if entry.text.trim().is_empty() {
                    entry.main_entry.as_str()
                } else {
                    entry.text.as_str()
                };
                let pg = page_badge(Some(entry.page_index));
                let detail = match entry.cross_ref_text.as_deref().map(str::trim) {
                    Some(xref) if !xref.is_empty() && !pg.is_empty() => format!("{xref} · {pg}"),
                    Some(xref) if !xref.is_empty() => truncate_label(xref),
                    _ => pg,
                };
                NavigatorObjectItem {
                    kind: NavigatorObjectKind::IndexEntries,
                    index,
                    label: truncate_label(raw_label),
                    detail,
                    target_paragraph_id: Some(entry.paragraph_id),
                    target_node_id: None,
                    target_part_id: None,
                    bookmark_name: None,
                    page_index: Some(entry.page_index),
                }
            })
            .collect();
    }
    let mut items = Vec::new();
    for (pid, instr) in field_instrs {
        if let FieldKind::Xe {
            text,
            main_entry,
            cross_ref_text,
            ..
        } = parse_field_instruction(instr)
        {
            let raw_label = if text.trim().is_empty() {
                main_entry
            } else {
                text
            };
            let page_index = page_map.get(pid).copied();
            let pg = page_badge(page_index);
            let detail = match cross_ref_text.as_deref().map(str::trim) {
                Some(xref) if !xref.is_empty() && !pg.is_empty() => format!("{xref} · {pg}"),
                Some(xref) if !xref.is_empty() => truncate_label(xref),
                _ => pg,
            };
            items.push(NavigatorObjectItem {
                kind: NavigatorObjectKind::IndexEntries,
                index: items.len(),
                label: truncate_label(&raw_label),
                detail,
                target_paragraph_id: Some(*pid),
                target_node_id: None,
                target_part_id: None,
                bookmark_name: None,
                page_index,
            });
        }
    }
    items
}

fn collect_citation_items(
    session: &EditorSession,
    field_instrs: &[(NodeId, String)],
    page_map: &BTreeMap<NodeId, usize>,
) -> Vec<NavigatorObjectItem> {
    let bib = read_bibliography_from_package(session.package());
    let mut tag_ordinals: BTreeMap<String, usize> = BTreeMap::new();
    let mut items = Vec::new();
    for (pid, instr) in field_instrs {
        if let FieldKind::Citation {
            tag,
            pages,
            suppress_author,
            suppress_year,
            suppress_title,
        } = parse_field_instruction(instr)
        {
            let next_ord = tag_ordinals.len() + 1;
            let ieee_idx = *tag_ordinals.entry(tag.clone()).or_insert(next_ord);
            let display = bib.sources.get(&tag).map_or_else(
                || tag.clone(),
                |src| {
                    format_inline_citation(
                        src,
                        bib.selected_style,
                        Some(ieee_idx),
                        pages.as_deref(),
                        suppress_author,
                        suppress_year,
                        suppress_title,
                    )
                },
            );
            let page_index = page_map.get(pid).copied();
            items.push(NavigatorObjectItem {
                kind: NavigatorObjectKind::Citations,
                index: items.len(),
                label: truncate_label(&display),
                detail: page_badge(page_index),
                target_paragraph_id: Some(*pid),
                target_node_id: None,
                target_part_id: None,
                bookmark_name: None,
                page_index,
            });
        }
    }
    items
}

fn first_paragraph_in_block(elem: &OoxmlElement) -> Option<NodeId> {
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        return Some(elem.id);
    }
    let mut stack = vec![elem];
    while let Some(cur) = stack.pop() {
        if cur.kind == NodeKind::Paragraph || cur.is_wml("p") {
            return Some(cur.id);
        }
        for child in cur.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

fn collect_subdoc_ids_in_elem(elem: &OoxmlElement, depth: usize, out: &mut Vec<NodeId>) {
    if depth > 16 {
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            if ce.kind == NodeKind::SubDoc || ce.is_wml("subDoc") {
                out.push(ce.id);
            } else {
                collect_subdoc_ids_in_elem(ce, depth + 1, out);
            }
        }
    }
}

fn walk_subdoc_target_block(
    el: &OoxmlElement,
    depth: usize,
    last_para: &mut Option<NodeId>,
    leading_subdocs: &mut Vec<NodeId>,
    map: &mut BTreeMap<NodeId, NodeId>,
) {
    if depth > 16 || el.is_wml("sectPr") {
        return;
    }
    if el.kind == NodeKind::SubDoc || el.is_wml("subDoc") {
        if let Some(pid) = *last_para {
            map.insert(el.id, pid);
        } else {
            leading_subdocs.push(el.id);
        }
        return;
    }
    if el.kind == NodeKind::Paragraph || el.is_wml("p") {
        let mut subdocs_in_para = Vec::new();
        collect_subdoc_ids_in_elem(el, 0, &mut subdocs_in_para);
        let has_text = !project_final_paragraph_text(el).trim().is_empty();
        if !subdocs_in_para.is_empty() && !has_text {
            for sid in subdocs_in_para {
                if let Some(pid) = *last_para {
                    map.insert(sid, pid);
                } else {
                    leading_subdocs.push(sid);
                }
            }
            return;
        }
        for sid in leading_subdocs.drain(..) {
            map.insert(sid, el.id);
        }
        for sid in subdocs_in_para {
            map.insert(sid, el.id);
        }
        *last_para = Some(el.id);
        return;
    }
    if (el.kind == NodeKind::ContentControl || el.is_wml("sdt"))
        && let Some(content) = el
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
    {
        for child in &content.children {
            if let Some(ce) = child.as_element() {
                walk_subdoc_target_block(ce, depth + 1, last_para, leading_subdocs, map);
            }
        }
        return;
    }
    if let Some(pid) = first_paragraph_in_block(el) {
        for sid in leading_subdocs.drain(..) {
            map.insert(sid, pid);
        }
        *last_para = Some(pid);
    }
}

fn resolve_subdoc_target_paragraphs(session: &EditorSession) -> BTreeMap<NodeId, NodeId> {
    let mut map = BTreeMap::new();
    let Some(body) = session
        .package()
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
    else {
        return map;
    };

    let mut last_para: Option<NodeId> = None;
    let mut leading_subdocs: Vec<NodeId> = Vec::new();
    for child in &body.children {
        if let Some(el) = child.as_element() {
            walk_subdoc_target_block(el, 0, &mut last_para, &mut leading_subdocs, &mut map);
        }
    }
    map
}

fn collect_subdocument_items(
    session: &EditorSession,
    subdoc_pages: &BTreeMap<NodeId, usize>,
    page_map: &BTreeMap<NodeId, usize>,
) -> Vec<NavigatorObjectItem> {
    let subdocs = list_master_subdocs(session.package());
    if subdocs.is_empty() {
        return Vec::new();
    }
    let target_paras = resolve_subdoc_target_paragraphs(session);
    subdocs
        .into_iter()
        .enumerate()
        .map(|(index, entry)| {
            let target_pid = target_paras.get(&entry.node_id).copied();
            let page_index = subdoc_pages
                .get(&entry.node_id)
                .copied()
                .or_else(|| target_pid.and_then(|pid| page_map.get(&pid).copied()));
            let raw_label = if entry.target_path.trim().is_empty() {
                format!("#{}", index + 1)
            } else {
                entry.target_path
            };
            NavigatorObjectItem {
                kind: NavigatorObjectKind::Subdocuments,
                index,
                label: truncate_label(&raw_label),
                detail: page_badge(page_index),
                target_paragraph_id: target_pid,
                target_node_id: None,
                target_part_id: None,
                bookmark_name: None,
                page_index,
            }
        })
        .collect()
}

fn parse_category_items(
    payload: &Value,
    kind: NavigatorObjectKind,
    maps: &LayoutPageMaps,
) -> Vec<NavigatorObjectItem> {
    let Some(arr) = payload.get(kind.json_key()).and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .enumerate()
        .map(|(fallback_idx, entry)| parse_single_item(kind, fallback_idx, entry, maps))
        .collect()
}

fn parse_node_id(entry: &Value, key: &str) -> Option<NodeId> {
    entry.get(key).and_then(Value::as_u64).map(NodeId)
}

fn truncate_label(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= MAX_LABEL_CHARS {
        return trimmed.to_owned();
    }
    let mut out: String = trimmed.chars().take(MAX_LABEL_CHARS - 1).collect();
    out.push('…');
    out
}

fn page_badge(page_index: Option<usize>) -> String {
    page_index.map_or_else(String::new, |p| format!("p. {}", p + 1))
}

fn parse_single_item(
    kind: NavigatorObjectKind,
    fallback_idx: usize,
    entry: &Value,
    maps: &LayoutPageMaps,
) -> NavigatorObjectItem {
    let index = entry
        .get("index")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(fallback_idx);
    let target_pid = match kind {
        NavigatorObjectKind::Footnotes | NavigatorObjectKind::Endnotes => {
            parse_node_id(entry, "refParagraphId").or_else(|| parse_node_id(entry, "paragraphId"))
        }
        _ => parse_node_id(entry, "paragraphId"),
    };
    let target_node_id = parse_node_id(entry, "nodeId");
    let page_index = maps.resolve_page(target_node_id, target_pid);
    let (label, detail, bookmark_name) = format_item_text(kind, index, entry, page_index);
    NavigatorObjectItem {
        kind,
        index,
        label,
        detail,
        target_paragraph_id: target_pid,
        target_node_id,
        target_part_id: None,
        bookmark_name,
        page_index,
    }
}

fn str_field<'a>(entry: &'a Value, key: &str) -> &'a str {
    entry.get(key).and_then(Value::as_str).unwrap_or("")
}

fn format_item_text(
    kind: NavigatorObjectKind,
    index: usize,
    entry: &Value,
    page_index: Option<usize>,
) -> (String, String, Option<String>) {
    let num = index + 1;
    let pg = page_badge(page_index);
    match kind {
        NavigatorObjectKind::Tables => {
            let rows = entry.get("rows").and_then(Value::as_u64).unwrap_or(0);
            let cols = entry.get("cols").and_then(Value::as_u64).unwrap_or(0);
            (format!("#{num} ({rows}×{cols})"), pg, None)
        }
        NavigatorObjectKind::Images => {
            let name = str_field(entry, "name").trim();
            let alt = str_field(entry, "altText").trim();
            let lbl = if !name.is_empty() {
                truncate_label(name)
            } else if !alt.is_empty() {
                truncate_label(alt)
            } else {
                format!("#{num}")
            };
            (lbl, pg, None)
        }
        NavigatorObjectKind::Bookmarks => {
            let name = str_field(entry, "name").trim();
            let lbl = if name.is_empty() {
                format!("#{num}")
            } else {
                truncate_label(name)
            };
            (lbl, pg, (!name.is_empty()).then(|| name.to_owned()))
        }
        NavigatorObjectKind::Sections => {
            let sec_num = entry
                .get("number")
                .and_then(Value::as_u64)
                .unwrap_or(num as u64);
            let brk = str_field(entry, "breakType");
            let detail = if brk.is_empty() {
                pg
            } else if pg.is_empty() {
                brk.to_owned()
            } else {
                format!("{brk} · {pg}")
            };
            (format!("#{sec_num}"), detail, None)
        }
        NavigatorObjectKind::Hyperlinks => {
            let text = str_field(entry, "text").trim();
            let target = str_field(entry, "target").trim();
            let lbl = if !text.is_empty() {
                truncate_label(text)
            } else if !target.is_empty() {
                truncate_label(target)
            } else {
                format!("#{num}")
            };
            let detail = if !target.is_empty() {
                truncate_label(target)
            } else {
                pg
            };
            (lbl, detail, None)
        }
        NavigatorObjectKind::Footnotes | NavigatorObjectKind::Endnotes => {
            let note_id = entry
                .get("noteId")
                .and_then(Value::as_i64)
                .unwrap_or(num as i64);
            let preview = str_field(entry, "preview").trim();
            let lbl = if preview.is_empty() {
                format!("[{note_id}]")
            } else {
                format!("[{note_id}] {}", truncate_label(preview))
            };
            (lbl, pg, None)
        }
        NavigatorObjectKind::Comments => {
            let author = str_field(entry, "author").trim();
            let preview = str_field(entry, "preview").trim();
            let lbl = match (author.is_empty(), preview.is_empty()) {
                (false, false) => format!("{author}: {}", truncate_label(preview)),
                (false, true) => author.to_owned(),
                (true, false) => truncate_label(preview),
                (true, true) => format!("#{num}"),
            };
            (lbl, pg, None)
        }
        NavigatorObjectKind::Fields => {
            let fkind = str_field(entry, "kind").trim();
            let instr = str_field(entry, "instruction").trim();
            let lbl = if !instr.is_empty() {
                truncate_label(instr)
            } else if !fkind.is_empty() {
                fkind.to_owned()
            } else {
                format!("#{num}")
            };
            (lbl, pg, None)
        }
        NavigatorObjectKind::Captions
        | NavigatorObjectKind::IndexEntries
        | NavigatorObjectKind::Citations
        | NavigatorObjectKind::Subdocuments
        | NavigatorObjectKind::ShapesAndTextBoxes
        | NavigatorObjectKind::SmartArt
        | NavigatorObjectKind::Equations
        | NavigatorObjectKind::MediaOle
        | NavigatorObjectKind::FormControls => {
            let text = str_field(entry, "label").trim();
            let lbl = if text.is_empty() {
                format!("#{num}")
            } else {
                truncate_label(text)
            };
            (lbl, pg, None)
        }
    }
}

/// Renders the categorized collapsible Object Navigator tree for `NavigationTabKind::Objects`.
#[must_use]
pub fn render_nav_objects_body(
    model: &ObjectNavigatorModel,
    collapsed: &BTreeSet<NavigatorObjectKind>,
    vis: &FeatureVisibility,
    cat: &Catalog,
    on_toggle_category: NavigatorCategoryToggleCallback,
    on_jump_object: NavigatorObjectJumpCallback,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .py_2()
        .pl_2()
        .pr(px(nav_scroll_content_padding_right_px(8.0)))
        .gap_1();

    let visible_categories: Vec<_> = model
        .categories
        .iter()
        .filter(|g| vis.is_navigator_kind_visible(g.kind))
        .collect();
    let visible_total: usize = visible_categories.iter().map(|g| g.items.len()).sum();

    if visible_total == 0 {
        return list
            .child(
                div()
                    .p_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("navigator.empty")),
            )
            .into_any_element();
    }

    for group in visible_categories {
        let kind = group.kind;
        let is_collapsed = collapsed.contains(&kind) || group.items.is_empty();
        let chevron = if is_collapsed {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        let toggle_cb = Rc::clone(&on_toggle_category);
        let category_header = div()
            .id(SharedString::from(format!(
                "nav-obj-cat-{}",
                kind.json_key()
            )))
            .px_2()
            .py_1()
            .rounded_sm()
            .when(!group.items.is_empty(), |el| el.cursor_pointer())
            .on_click(move |_, window, cx| toggle_cb(kind, window, cx))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_row_dir(cx)
                    .justify_between()
                    .items_center()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .flex_1()
                            .flex_row_dir(cx)
                            .items_center()
                            .gap_1p5()
                            .min_w_0()
                            .child(lucide_15_icon(chevron).size(px(12.0)))
                            .child(lucide_15_icon(kind.icon()).size(px(13.0)))
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate()
                                    .child(cat.translate(kind.i18n_key())),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{}", group.total_count)),
                    ),
            );
        list = list.child(category_header);

        if !is_collapsed {
            for (idx, item) in group.items.iter().enumerate() {
                let jump_cb = Rc::clone(&on_jump_object);
                let item_cloned = item.clone();
                let detail = item.detail.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!(
                            "nav-obj-item-{}-{idx}",
                            kind.json_key()
                        )))
                        .px_2()
                        .py_0p5()
                        .ps(px(22.0), cx)
                        .rounded_sm()
                        .cursor_pointer()
                        .on_click(move |_, window, cx| jump_cb(item_cloned.clone(), window, cx))
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .flex_row_dir(cx)
                                .justify_between()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .truncate()
                                        .child(item.label.clone()),
                                )
                                .when(!detail.is_empty(), |row| {
                                    row.child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(detail),
                                    )
                                }),
                        ),
                );
            }
        }
    }

    list.into_any_element()
}

#[cfg(test)]
mod tests {
    use rocx_commands::{EditorSession, SessionConfig};
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_RELS,
        CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_ENDNOTES, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use super::{
        NavigatorObjectKind, collect_object_navigator, jump_to_navigator_object, truncate_label,
    };

    #[test]
    fn blank_document_object_navigator_has_default_section_and_zero_other_objects() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let layout = session.ensure_layout().expect("layout").clone();
        let model = collect_object_navigator(&mut session, Some(&layout));

        assert_eq!(model.count(NavigatorObjectKind::Sections), 1);
        assert_eq!(model.count(NavigatorObjectKind::Tables), 0);
        assert_eq!(model.count(NavigatorObjectKind::Images), 0);
        assert_eq!(model.count(NavigatorObjectKind::Bookmarks), 0);
        assert_eq!(model.count(NavigatorObjectKind::Hyperlinks), 0);
        assert_eq!(model.count(NavigatorObjectKind::Footnotes), 0);
        assert_eq!(model.count(NavigatorObjectKind::Endnotes), 0);
        assert_eq!(model.count(NavigatorObjectKind::Comments), 0);
        assert_eq!(model.count(NavigatorObjectKind::Fields), 0);
        assert_eq!(model.count(NavigatorObjectKind::Captions), 0);
        assert_eq!(model.count(NavigatorObjectKind::IndexEntries), 0);
        assert_eq!(model.count(NavigatorObjectKind::Citations), 0);
        assert_eq!(model.count(NavigatorObjectKind::Subdocuments), 0);
        assert_eq!(model.total_objects(), 1);
        assert!(model.heading_stats.is_empty());
        assert!(
            model
                .heading_stats_for(rocx_contracts::NodeId(999))
                .is_none()
        );
    }

    #[test]
    fn object_navigator_covers_sections_endnotes_fields_and_label_truncation() {
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple></w:p>
                <w:p><w:r><w:t>Endnote anchor</w:t></w:r><w:r><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="nextPage"/></w:sectPr></w:pPr><w:r><w:t>Sec 1 end</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec 2 start</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let endnotes_xml = format!(
            r#"<w:endnotes xmlns:w="{WML_NS}">
              <w:endnote w:id="1"><w:p><w:r><w:t>Endnote body</w:t></w:r></w:p></w:endnote>
            </w:endnotes>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="r3" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/endnotes.xml".to_owned(), endnotes_xml.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let layout = session.ensure_layout().unwrap().clone();
        let model = collect_object_navigator(&mut session, Some(&layout));

        assert_eq!(model.count(NavigatorObjectKind::Fields), 1);
        assert_eq!(model.count(NavigatorObjectKind::Endnotes), 1);
        assert_eq!(model.count(NavigatorObjectKind::Sections), 2);

        for kind in [
            NavigatorObjectKind::Fields,
            NavigatorObjectKind::Endnotes,
            NavigatorObjectKind::Sections,
        ] {
            let item = &model.items(kind)[0];
            let expected = item.target_paragraph_id.expect("target pid");
            jump_to_navigator_object(&mut session, item).expect("jump ok");
            assert_eq!(session.selection().focus().paragraph_id, expected);
        }

        let long = "x".repeat(100);
        let truncated = truncate_label(&long);
        assert_eq!(truncated.chars().count(), 64);
        assert!(truncated.ends_with('…'));
    }

    #[test]
    fn object_navigator_formats_edge_cases_and_rejects_out_of_range_jump() {
        use rocx_contracts::NodeId;
        use serde_json::json;

        use super::{NavigatorObjectItem, format_item_text};

        for kind in NavigatorObjectKind::ALL {
            assert!(!kind.i18n_key().is_empty());
            assert!(!kind.goto_kind().is_empty());
            assert!(!kind.json_key().is_empty());
            let _ = kind.icon();
            let (lbl, _, _) = format_item_text(kind, 0, &json!({}), Some(2));
            assert!(!lbl.is_empty());
        }

        let (img_alt_lbl, img_pg, _) = format_item_text(
            NavigatorObjectKind::Images,
            0,
            &json!({ "name": "", "altText": "Diagram A" }),
            Some(0),
        );
        assert_eq!(img_alt_lbl, "Diagram A");
        assert_eq!(img_pg, "p. 1");

        let (hl_target_lbl, hl_detail, _) = format_item_text(
            NavigatorObjectKind::Hyperlinks,
            0,
            &json!({ "text": "", "target": "https://rocx.dev" }),
            None,
        );
        assert_eq!(hl_target_lbl, "https://rocx.dev");
        assert_eq!(hl_detail, "https://rocx.dev");

        let (cmt_author_only, _, _) = format_item_text(
            NavigatorObjectKind::Comments,
            0,
            &json!({ "author": "Alice", "preview": "" }),
            None,
        );
        assert_eq!(cmt_author_only, "Alice");

        let (cmt_preview_only, _, _) = format_item_text(
            NavigatorObjectKind::Comments,
            0,
            &json!({ "author": "", "preview": "Note" }),
            None,
        );
        assert_eq!(cmt_preview_only, "Note");

        let (fld_kind_only, _, _) = format_item_text(
            NavigatorObjectKind::Fields,
            0,
            &json!({ "kind": "REF", "instruction": "" }),
            None,
        );
        assert_eq!(fld_kind_only, "REF");

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let stale = NavigatorObjectItem {
            kind: NavigatorObjectKind::Tables,
            index: 99,
            label: "#100".to_owned(),
            detail: String::new(),
            target_paragraph_id: Some(NodeId(999)),
            target_node_id: None,
            target_part_id: None,
            bookmark_name: None,
            page_index: None,
        };
        assert!(jump_to_navigator_object(&mut session, &stale).is_err());
    }

    #[test]
    fn object_navigator_lists_m17_captions_index_entries_citations_and_subdocs() {
        use rocx_commands::CommandRequest;
        use rocx_contracts::CommandId;
        use rocx_i18n::{Locale, catalog};
        use serde_json::json;

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let p0 = session.store().body().index().paragraphs()[0];
        let exec = |s: &mut EditorSession, cmd: &str, params: serde_json::Value| {
            s.execute_command(CommandRequest::new(
                CommandId::new(cmd).expect("valid cmd"),
                params,
            ))
        };

        exec(
            &mut session,
            "bibliography.upsertSource",
            json!({
                "tag": "Smith2024",
                "sourceType": "Book",
                "title": "Systems Design",
                "authors": [{ "first": "Jane", "middle": "", "last": "Smith" }],
                "year": "2024",
                "publisher": "Acme"
            }),
        )
        .expect("upsert source");

        exec(
            &mut session,
            "edit.insertText",
            json!({ "paragraphId": p0.0, "offset": 0, "text": "Intro body" }),
        )
        .expect("insert intro");
        exec(&mut session, "edit.splitParagraph", json!({})).expect("split 1");
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Citation host " }),
        )
        .expect("insert cite host");
        exec(&mut session, "edit.splitParagraph", json!({})).expect("split 2");
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Index host " }),
        )
        .expect("insert index host");

        let pids = session.store().body().index().paragraphs().to_vec();
        let cite_pid = pids[1];
        let xe_pid = pids[2];

        exec(
            &mut session,
            "bibliography.insertCitation",
            json!({
                "paragraphId": cite_pid.0,
                "offset": 14,
                "tag": "Smith2024",
                "pages": "42",
            }),
        )
        .expect("insert citation");

        exec(
            &mut session,
            "insert.caption",
            json!({
                "anchorParagraphId": cite_pid.0,
                "label": "Figure",
                "text": "Architecture Diagram",
                "position": "below"
            }),
        )
        .expect("insert caption");

        exec(
            &mut session,
            "insert.markIndexEntry",
            json!({
                "paragraphId": xe_pid.0,
                "offset": 0,
                "mainEntry": "Sorting",
                "subEntry": "Quicksort",
            }),
        )
        .expect("insert xe");

        exec(
            &mut session,
            "master.insertSubDocument",
            json!({
                "insertAfterBlockId": xe_pid.0,
                "targetPath": "chapters/ch1.docx",
            }),
        )
        .expect("insert subdoc without fs io");

        let layout = session.ensure_layout().expect("layout").clone();
        let model = collect_object_navigator(&mut session, Some(&layout));

        assert_eq!(model.count(NavigatorObjectKind::Captions), 1);
        assert_eq!(model.count(NavigatorObjectKind::IndexEntries), 1);
        assert_eq!(model.count(NavigatorObjectKind::Citations), 1);
        assert_eq!(model.count(NavigatorObjectKind::Subdocuments), 1);

        let cap_item = &model.items(NavigatorObjectKind::Captions)[0];
        assert!(cap_item.label.contains("Figure"));
        assert!(cap_item.label.contains("Architecture Diagram"));

        let xe_item = &model.items(NavigatorObjectKind::IndexEntries)[0];
        assert!(xe_item.label.contains("Sorting"));

        let cit_item = &model.items(NavigatorObjectKind::Citations)[0];
        assert!(cit_item.label.contains("Smith"));
        assert_eq!(cit_item.target_paragraph_id, Some(cite_pid));

        let sub_item = &model.items(NavigatorObjectKind::Subdocuments)[0];
        assert_eq!(sub_item.label, "chapters/ch1.docx");
        assert_eq!(sub_item.target_paragraph_id, Some(xe_pid));

        for kind in [
            NavigatorObjectKind::Captions,
            NavigatorObjectKind::IndexEntries,
            NavigatorObjectKind::Citations,
            NavigatorObjectKind::Subdocuments,
        ] {
            let item = &model.items(kind)[0];
            let expected_pid = item.target_paragraph_id.expect("target pid");
            let page_idx = jump_to_navigator_object(&mut session, item).expect("jump ok");
            assert!(page_idx.is_some());
            assert_eq!(session.selection().focus().paragraph_id, expected_pid);
            for loc in Locale::ALL {
                assert!(!catalog(loc).translate(kind.i18n_key()).trim().is_empty());
            }
        }
    }

    fn build_navigator_test_session(body_xml: &str) -> EditorSession {
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                {body_xml}
                <w:sectPr/>
              </w:body>
            </w:document>"#
        );
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <Types xmlns="{OPC_CONTENT_TYPES_NS}">
              <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
              <Default Extension="xml" ContentType="application/xml"/>
              <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
              <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
              <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <Relationships xmlns="{OPC_RELS_NS}">
              <Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>
            </Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <Relationships xmlns="{OPC_RELS_NS}">
              <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
              <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
            </Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("pkg")
            .0;
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session")
    }

    #[test]
    fn object_navigator_nested_complex_fields_preserve_outer_instructions() {
        let mut session = build_navigator_test_session(
            r#"<w:p>
                <w:r><w:t>Figure </w:t></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> SEQ Figure </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>1</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:instrText xml:space="preserve"> \* ARABIC </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>1</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p>
            <w:p>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> CITATION Smith2024 </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> DOCPROPERTY Year </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>2024</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:instrText xml:space="preserve"> \p 15 </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>(Smith, 2024, p. 15)</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> XE "OuterIndex" </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> REF Bm </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:instrText xml:space="preserve"> \b </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p>"#,
        );
        let instrs = super::scan_body_field_instructions(session.package().main_part());
        assert!(
            instrs
                .iter()
                .any(|(_, i)| i.contains("SEQ Figure") && i.contains("ARABIC")),
            "outer SEQ instruction was truncated/corrupted: {instrs:?}"
        );
        assert!(
            instrs
                .iter()
                .any(|(_, i)| i.contains("CITATION Smith2024") && i.contains(r"\p 15")),
            "outer CITATION instruction was truncated/corrupted: {instrs:?}"
        );
        assert!(
            instrs
                .iter()
                .any(|(_, i)| i.contains(r#"XE "OuterIndex""#) && i.contains(r"\b")),
            "outer XE instruction was truncated/corrupted: {instrs:?}"
        );

        let model = collect_object_navigator(&mut session, None);
        assert_eq!(model.count(NavigatorObjectKind::Captions), 1);
        assert_eq!(model.count(NavigatorObjectKind::Citations), 1);
        assert_eq!(model.count(NavigatorObjectKind::IndexEntries), 1);
        assert_eq!(
            model.items(NavigatorObjectKind::Citations)[0].label,
            "Smith2024"
        );
        assert_eq!(
            model.items(NavigatorObjectKind::IndexEntries)[0].label,
            "OuterIndex"
        );
    }

    #[test]
    fn object_navigator_excludes_deleted_and_moved_from_fields() {
        let mut session = build_navigator_test_session(
            r#"<w:p>
                <w:r><w:t>Live Caption </w:t></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> SEQ Figure \* ARABIC </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>1</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:del w:id="1" w:author="Alice" w:date="2026-01-01T00:00:00Z">
                    <w:r><w:delText>Deleted Caption </w:delText></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:delInstrText xml:space="preserve"> SEQ Figure \* ARABIC </w:delInstrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:delText>2</w:delText></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:delInstrText xml:space="preserve"> XE "DeletedIndex" </w:delInstrText></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:delInstrText xml:space="preserve"> CITATION Deleted2020 </w:delInstrText></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:del>
                <w:moveFrom w:id="2" w:author="Bob" w:date="2026-01-01T00:00:00Z">
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> SEQ Table \* ARABIC </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> XE "MovedIndex" </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> CITATION Moved2021 </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:moveFrom>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:delInstrText xml:space="preserve"> CITATION DelInstrOnly </w:delInstrText></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> CITATION Live2025 </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>(Live, 2025)</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> XE "LiveIndex" </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p>"#,
        );
        let model = collect_object_navigator(&mut session, None);
        assert_eq!(model.count(NavigatorObjectKind::Captions), 1);
        assert_eq!(model.count(NavigatorObjectKind::IndexEntries), 1);
        assert_eq!(model.count(NavigatorObjectKind::Citations), 1);
        assert_eq!(
            model.items(NavigatorObjectKind::IndexEntries)[0].label,
            "LiveIndex"
        );
        assert_eq!(
            model.items(NavigatorObjectKind::Citations)[0].label,
            "Live2025"
        );
    }

    #[test]
    fn m18_navigator_categories_cover_textboxes_header_controls_and_stale_target_error() {
        use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
        use rocx_contracts::CommandId;
        use rocx_i18n::{Locale, catalog};
        use serde_json::json;

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        for loc in Locale::ALL {
            let cat = catalog(loc);
            for kind in NavigatorObjectKind::ALL {
                let text = cat.translate(kind.i18n_key());
                assert!(
                    !text.trim().is_empty() && !text.starts_with("??"),
                    "missing navigator key `{}` in {loc:?}",
                    kind.i18n_key()
                );
            }
        }

        session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.textBox").unwrap(),
                json!({ "text": "Sidebar Callout" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.headerFooter").unwrap(),
                json!({ "kind": "header", "type": "default" }),
            ))
            .unwrap();
        let main_id = session.package().main_part_id().clone();
        let header_rel_id = session
            .package()
            .relationships()
            .for_owner(Some(&main_id))
            .iter()
            .find(|r| r.rel_type == rocx_store::REL_TYPE_HEADER)
            .expect("header relationship")
            .id
            .clone();
        session
            .set_story_and_collapse(rocx_store::StoryScope::HeaderFooter {
                rel_id: header_rel_id,
            })
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.contentControl").unwrap(),
                json!({ "kind": "checkbox", "alias": "HeaderApprove", "inline": false }),
            ))
            .unwrap();

        let layout = session.ensure_layout().unwrap().clone();
        let model = collect_object_navigator(&mut session, Some(&layout));
        assert_eq!(model.count(NavigatorObjectKind::ShapesAndTextBoxes), 1);
        assert!(
            model.items(NavigatorObjectKind::ShapesAndTextBoxes)[0]
                .label
                .contains("Sidebar Callout")
        );
        assert_eq!(model.count(NavigatorObjectKind::FormControls), 1);
        assert_eq!(
            model.items(NavigatorObjectKind::FormControls)[0].label,
            "HeaderApprove"
        );

        let tb_item = &model.items(NavigatorObjectKind::ShapesAndTextBoxes)[0];
        jump_to_navigator_object(&mut session, tb_item).expect("jump to text box");
        assert_eq!(
            session.selection().selected_drawing(),
            tb_item.target_node_id
        );

        let hdr_ctl = &model.items(NavigatorObjectKind::FormControls)[0];
        jump_to_navigator_object(&mut session, hdr_ctl).expect("jump to header control");
        assert_eq!(session.selection().selected_sdt(), hdr_ctl.target_node_id);

        let stale = super::NavigatorObjectItem {
            kind: NavigatorObjectKind::FormControls,
            index: 0,
            label: "Deleted".to_owned(),
            detail: String::new(),
            target_paragraph_id: hdr_ctl.target_paragraph_id,
            target_node_id: Some(rocx_contracts::NodeId(999_999)),
            target_part_id: hdr_ctl.target_part_id.clone(),
            bookmark_name: None,
            page_index: None,
        };
        assert!(jump_to_navigator_object(&mut session, &stale).is_err());
    }

    #[test]
    fn issue3_multiple_images_in_one_paragraph_across_pages_report_distinct_page_numbers() {
        let dir = std::env::temp_dir().join(format!(
            "rocx-issue3-pages-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let img_path = dir.join("tall.png");
        let img = image::RgbaImage::from_pixel(40, 40, image::Rgba([30, 120, 200, 255]));
        img.save(&img_path).unwrap();

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        // 3 tall images (5" x 6" = 4_572_000 x 5_486_400 EMU) in the same paragraph force 3 pages.
        for name in ["Tall A", "Tall B", "Tall C"] {
            session
                .execute_command(super::CommandRequest::new(
                    rocx_contracts::CommandId::new("image.insert").unwrap(),
                    serde_json::json!({
                        "path": img_path.to_string_lossy(),
                        "contentType": "image/png",
                        "name": name,
                        "widthEmu": 4_572_000,
                        "heightEmu": 5_486_400,
                    }),
                ))
                .unwrap();
        }
        let layout = session.ensure_layout().unwrap().clone();
        assert!(
            layout.pages.len() >= 3,
            "expected at least 3 pages for 3 tall images, got {}",
            layout.pages.len()
        );

        let model = collect_object_navigator(&mut session, Some(&layout));
        let images = model.items(NavigatorObjectKind::Images);
        assert_eq!(images.len(), 3);
        let pages: Vec<Option<usize>> = images.iter().map(|i| i.page_index).collect();
        assert_eq!(pages, vec![Some(0), Some(1), Some(2)]);
        assert!(images[0].detail.contains("p. 1"));
        assert!(images[1].detail.contains("p. 2"));
        assert!(images[2].detail.contains("p. 3"));

        let jumped_page = jump_to_navigator_object(&mut session, &images[2]).unwrap();
        assert_eq!(jumped_page, Some(2));
        assert_eq!(
            session.selection().selected_drawing(),
            images[2].target_node_id
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_subdoc_target_paragraphs_handles_wrapped_mixed_bare_and_sdt_subdocs() {
        use rocx_contracts::ResourceLimits;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, REL_TYPE_SUBDOCUMENT,
            RELS_NS, write_zip_deterministic,
        };

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId10" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch0.docx" TargetMode="External"/>
                <Relationship Id="rId11" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch1.docx" TargetMode="External"/>
                <Relationship Id="rId12" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch2.docx" TargetMode="External"/>
                <Relationship Id="rId13" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch3.docx" TargetMode="External"/>
            </Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>
                <w:p><w:subDoc r:id="rId10"/></w:p>
                <w:p><w:r><w:t>Lead Paragraph</w:t></w:r></w:p>
                <w:p><w:r><w:t>Mixed Paragraph</w:t></w:r><w:subDoc r:id="rId11"/></w:p>
                <w:subDoc r:id="rId12"/>
                <w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent><w:p><w:subDoc r:id="rId13"/></w:p></w:sdtContent></w:sdt>
                <w:sectPr/>
            </w:body></w:document>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            (
                "word/styles.xml".to_owned(),
                format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
            ),
            (
                "word/settings.xml".to_owned(),
                format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes(),
            ),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let layout = session.ensure_layout().unwrap().clone();
        let model = collect_object_navigator(&mut session, Some(&layout));
        let items = model.items(NavigatorObjectKind::Subdocuments);
        assert_eq!(items.len(), 4);

        let body_paras = session.store().body().index().paragraphs().to_vec();
        // Leading <w:p><w:subDoc/></w:p> resolves forward to "Lead Paragraph" (body_paras[1]).
        assert_eq!(items[0].target_paragraph_id, Some(body_paras[1]));
        // Mixed <w:p><w:r><w:t>Mixed Paragraph</w:t></w:r><w:subDoc/></w:p> resolves to itself (body_paras[2]).
        assert_eq!(items[1].target_paragraph_id, Some(body_paras[2]));
        // Bare <w:subDoc/> resolves backward to body_paras[2].
        assert_eq!(items[2].target_paragraph_id, Some(body_paras[2]));
        // SDT-wrapped <w:p><w:subDoc/></w:p> resolves backward to body_paras[2].
        assert_eq!(items[3].target_paragraph_id, Some(body_paras[2]));
    }
}
