use super::{
    BTreeMap, NodeId, NoteEntry, OoxmlPackage, OoxmlPart, REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES,
    find_related_or_fallback_part, index_note_descendants, part_name_key,
};

pub(super) struct NoteCatalog<'a> {
    pub(super) footnotes: BTreeMap<i32, NoteEntry<'a>>,
    pub(super) endnotes: BTreeMap<i32, NoteEntry<'a>>,
    pub(super) block_owner: BTreeMap<(String, NodeId), (bool, i32)>,
}

impl<'a> NoteCatalog<'a> {
    pub(super) fn from_package(pkg: &'a OoxmlPackage) -> Self {
        let mut catalog = Self {
            footnotes: BTreeMap::new(),
            endnotes: BTreeMap::new(),
            block_owner: BTreeMap::new(),
        };
        if let Some(part) =
            find_related_or_fallback_part(pkg, REL_TYPE_FOOTNOTES, "word/footnotes.xml")
        {
            catalog.index_part(part, true);
        }
        if let Some(part) =
            find_related_or_fallback_part(pkg, REL_TYPE_ENDNOTES, "word/endnotes.xml")
        {
            catalog.index_part(part, false);
        }
        catalog
    }

    pub(super) fn index_part(&mut self, part: &'a OoxmlPart, is_footnote: bool) {
        let expected = if is_footnote { "footnote" } else { "endnote" };
        let part_key = part_name_key(part.part_id.as_str());
        for child in &part.root.children {
            let Some(el) = child.as_element() else {
                continue;
            };
            if !el.is_wml(expected) {
                continue;
            }
            let Some(id) = el.wml_attr("id").and_then(|s| s.trim().parse::<i32>().ok()) else {
                continue;
            };
            let ntype = el.wml_attr("type").map(str::trim);
            if id <= 0
                || matches!(
                    ntype,
                    Some("separator" | "continuationSeparator" | "continuationNotice")
                )
            {
                continue;
            }
            index_note_descendants(el, &part_key, (is_footnote, id), 0, &mut self.block_owner);
            let entry = NoteEntry {
                part_id: part.part_id.clone(),
                element: el,
            };
            if is_footnote {
                self.footnotes.insert(id, entry);
            } else {
                self.endnotes.insert(id, entry);
            }
        }
    }

    pub(super) fn get(&self, is_footnote: bool, id: i32) -> Option<&NoteEntry<'a>> {
        if is_footnote {
            self.footnotes.get(&id)
        } else {
            self.endnotes.get(&id)
        }
    }
}

#[derive(Default)]
pub(super) struct NoteTracker {
    pub(super) labels: BTreeMap<(bool, i32), String>,
    pub(super) order: Vec<(bool, i32)>,
    pub(super) next_footnote_num: usize,
    pub(super) next_endnote_num: usize,
}

impl NoteTracker {
    pub(super) fn register(&mut self, is_footnote: bool, note_id: i32) -> String {
        if let Some(existing) = self.labels.get(&(is_footnote, note_id)) {
            return existing.clone();
        }
        let label = if is_footnote {
            self.next_footnote_num = self.next_footnote_num.saturating_add(1);
            self.next_footnote_num.to_string()
        } else {
            self.next_endnote_num = self.next_endnote_num.saturating_add(1);
            format!("endnote-{}", self.next_endnote_num)
        };
        self.labels.insert((is_footnote, note_id), label.clone());
        self.order.push((is_footnote, note_id));
        label
    }
}
